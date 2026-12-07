//! システムの情報の取得 (プラットフォームごとの部分)。

use std::io;

/// `uname(2)` の結果 (GNU の `struct utsname`)。各要素は NUL を含まないバイト列。
pub struct Utsname {
    pub sysname: Vec<u8>,
    pub nodename: Vec<u8>,
    pub release: Vec<u8>,
    pub version: Vec<u8>,
    pub machine: Vec<u8>,
}

/// `-o` の値 (GNU の `HOST_OPERATING_SYSTEM`。configure がホストの名前から決める)。
#[cfg(target_os = "linux")]
pub const OPERATING_SYSTEM: &str = "GNU/Linux";
/// `-o` の値 (GNU の `HOST_OPERATING_SYSTEM`。`darwin*` の先頭を大文字にしたもの)。
#[cfg(target_vendor = "apple")]
pub const OPERATING_SYSTEM: &str = "Darwin";
/// `-o` の値。ネイティブの Windows 向けの GNU は無いため、busybox-w32 の `uname -o` に合わせる。
#[cfg(windows)]
pub const OPERATING_SYSTEM: &str = "MS/Windows";
/// `-o` の値 (その他の Unix。カーネル名で近似する)。
#[cfg(all(unix, not(target_os = "linux"), not(target_vendor = "apple")))]
pub const OPERATING_SYSTEM: &str = std::env::consts::OS;

/// `uname(2)` を呼ぶ。
#[cfg(unix)]
pub fn uname() -> io::Result<Utsname> {
    // SAFETY: utsname は C の構造体 (固定長の char 配列だけ) で、全ビットが 0 でも正しい値
    let mut name: libc::utsname = unsafe { std::mem::zeroed() };
    // SAFETY: name は書き込み可能な utsname を指す
    if unsafe { libc::uname(&mut name) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(Utsname {
        sysname: c_field(&name.sysname),
        nodename: c_field(&name.nodename),
        release: c_field(&name.release),
        version: c_field(&name.version),
        machine: c_field(&name.machine),
    })
}

/// NUL で終わる char 配列の中身 (NUL が無ければ全体)。
#[cfg(unix)]
fn c_field(field: &[libc::c_char]) -> Vec<u8> {
    field
        .iter()
        // c_char は i8 か u8 (ターゲットによる)
        .map(|&c| u8::from_ne_bytes(c.to_ne_bytes()))
        .take_while(|&c| c != 0)
        .collect()
}

/// Windows での uname の近似。
///
/// - sysname: `Windows_NT` (環境変数 `OS` の値。busybox-w32 と同じ)
/// - nodename: DNS のホスト名 (`GetComputerNameExW(ComputerNameDnsHostname)`)
/// - release: `10.0` の形 (`RtlGetVersion` の major.minor。`GetVersionEx` は
///   マニフェストが無いと 6.2 を返すため使わない)
/// - version: ビルド番号 (`19045` 等)
/// - machine: OS のアーキテクチャ (`GetNativeSystemInfo`。32 ビットの実行ファイルを
///   64 ビットの OS で動かしても `x86_64` になる。Linux の 32 ビットのプロセスと同じ)
#[cfg(windows)]
pub fn uname() -> io::Result<Utsname> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::System::SystemInformation::{
        ComputerNameDnsHostname, GetComputerNameExW, GetNativeSystemInfo, OSVERSIONINFOW,
        SYSTEM_INFO,
    };

    // ホスト名 (DNS の名前は最大 255 文字)
    let mut buf = [0u16; 256];
    let mut len = buf.len() as u32;
    // SAFETY: buf は len 要素の書き込み可能な領域
    let ok = unsafe { GetComputerNameExW(ComputerNameDnsHostname, buf.as_mut_ptr(), &mut len) };
    let nodename = if ok != 0 {
        let host = OsString::from_wide(&buf[..len as usize]);
        fsh_common::osstr::to_bytes(&host).into_owned()
    } else {
        // gnulib の uname と同じ
        b"localhost".to_vec()
    };

    // SAFETY: OSVERSIONINFOW は整数と u16 の配列だけの構造体で、全ビットが 0 でも正しい値
    let mut ver: OSVERSIONINFOW = unsafe { std::mem::zeroed() };
    ver.dwOSVersionInfoSize = std::mem::size_of::<OSVERSIONINFOW>() as u32;
    // SAFETY: ver は大きさを設定した書き込み可能な OSVERSIONINFOW (RtlGetVersion は常に成功する)
    unsafe { RtlGetVersion(&mut ver) };

    // SAFETY: SYSTEM_INFO は整数とポインタだけの構造体で、全ビットが 0 でも正しい値
    let mut info: SYSTEM_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: info は書き込み可能な SYSTEM_INFO
    unsafe { GetNativeSystemInfo(&mut info) };
    // SAFETY: GetNativeSystemInfo は共用体のうち構造体の側 (アーキテクチャ) を設定する
    let arch = unsafe { info.Anonymous.Anonymous.wProcessorArchitecture };

    Ok(Utsname {
        sysname: b"Windows_NT".to_vec(),
        nodename,
        release: format!("{}.{}", ver.dwMajorVersion, ver.dwMinorVersion).into_bytes(),
        version: ver.dwBuildNumber.to_string().into_bytes(),
        machine: windows_machine(arch).as_bytes().to_vec(),
    })
}

/// `wProcessorArchitecture` から machine の名前 (gnulib の uname と、Linux の名前に合わせる)。
#[cfg(windows)]
fn windows_machine(arch: u16) -> &'static str {
    use windows_sys::Win32::System::SystemInformation::{
        PROCESSOR_ARCHITECTURE_AMD64, PROCESSOR_ARCHITECTURE_ARM, PROCESSOR_ARCHITECTURE_ARM64,
        PROCESSOR_ARCHITECTURE_IA64, PROCESSOR_ARCHITECTURE_INTEL,
    };
    match arch {
        PROCESSOR_ARCHITECTURE_AMD64 => "x86_64",
        PROCESSOR_ARCHITECTURE_INTEL => "i686",
        PROCESSOR_ARCHITECTURE_ARM64 => "aarch64",
        PROCESSOR_ARCHITECTURE_ARM => "arm",
        PROCESSOR_ARCHITECTURE_IA64 => "ia64",
        _ => "unknown",
    }
}

/// 環境変数 `env` (`UNAME_SYSNAME` 等) による値の上書き。
///
/// GNU は macOS でだけ受け付ける (`print_element_env`)。
#[cfg(target_vendor = "apple")]
pub fn env_override(env: &str) -> Option<Vec<u8>> {
    std::env::var_os(env).map(|v| fsh_common::osstr::to_bytes(&v).into_owned())
}

/// 環境変数 `env` (`UNAME_SYSNAME` 等) による値の上書き (macOS 以外では行わない)。
#[cfg(not(target_vendor = "apple"))]
pub fn env_override(_env: &str) -> Option<Vec<u8>> {
    None
}

/// `-p` の値。不明なら `None` (`unknown`。`-a` では省く)。`name` は取得済みの uname の結果。
///
/// Linux では Debian・Ubuntu・Fedora の coreutils (パッチ `80_fedora_sysinfo.patch`) と同じく
/// machine を返す (上流の GNU は `unknown`)。
#[cfg(target_os = "linux")]
pub fn processor(name: Option<&Utsname>) -> Option<Vec<u8>> {
    machine(name)
}

/// `-p` の値。GNU は macOS ではコンパイル時のアーキテクチャから決める。
#[cfg(target_vendor = "apple")]
pub fn processor(_name: Option<&Utsname>) -> Option<Vec<u8>> {
    if cfg!(any(target_arch = "aarch64", target_arch = "arm")) {
        Some(b"arm".to_vec())
    } else if cfg!(any(target_arch = "x86", target_arch = "x86_64")) {
        Some(b"i386".to_vec())
    } else if cfg!(any(target_arch = "powerpc", target_arch = "powerpc64")) {
        Some(b"powerpc".to_vec())
    } else {
        None
    }
}

/// `-p` の値 (上流の GNU と同じく不明)。
#[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
pub fn processor(_name: Option<&Utsname>) -> Option<Vec<u8>> {
    None
}

/// `-i` の値。Linux では `-p` と同じく machine を返す (Debian・Ubuntu のパッチ)。
#[cfg(target_os = "linux")]
pub fn hardware_platform(name: Option<&Utsname>) -> Option<Vec<u8>> {
    machine(name)
}

/// `-i` の値 (上流の GNU と同じく不明。macOS でも GNU は `unknown`)。
#[cfg(not(target_os = "linux"))]
pub fn hardware_platform(_name: Option<&Utsname>) -> Option<Vec<u8>> {
    None
}

/// machine。取得済みでなければ uname を呼ぶ (パッチと同じく失敗は無視する)。
#[cfg(target_os = "linux")]
fn machine(name: Option<&Utsname>) -> Option<Vec<u8>> {
    match name {
        Some(n) => Some(n.machine.clone()),
        None => uname().ok().map(|n| n.machine),
    }
}
