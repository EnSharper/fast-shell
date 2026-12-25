# fast-shell を現在の fish で有効にする。
#
#   source <展開したフォルダ>/activate.fish
#
# このフォルダの bin/ を PATH の先頭に追加し、プロンプトに "(fast-shell) " を付ける。
# 元に戻すには fast-shell-deactivate (または deactivate) を実行する。
# システムのコマンドは置き換えず、このシェルの中でだけ有効になる。
#
# プロンプトを変えたくない場合は FAST_SHELL_DISABLE_PROMPT を空でない値にしてから読み込む。

# このスクリプトのあるフォルダ (シンボリックリンクは解決する)。
# 使えないフォルダなら、有効化済みの状態も含めて何も変えずに終わるよう、先に確かめる
set -l _fast_shell_root (builtin realpath (dirname -- (status --current-filename)))
# (最上位の return は fish 3.4 より前では効かないため、残りは else の中に書く)
if test -z "$_fast_shell_root"; or not test -d "$_fast_shell_root/bin"
    echo "fast-shell: bin directory not found next to activate.fish" >&2
    false
else if string match -q '*:*' -- "$_fast_shell_root"
    # PATH は ":" で区切るので、":" を含むフォルダは入れられない (activate を参照)
    echo "fast-shell: cannot be enabled in a folder whose path contains ':'" >&2
    false
else
    # 有効化済みなら先に無効にする (二重に有効にしても PATH に重複させない)。
    # 有効化済みのシェルから起動した子シェルでは、関数は無く PATH と FAST_SHELL_HOME だけが
    # 引き継がれているので、そのフォルダ (別のバージョンのこともある) の bin を PATH から取り除く。
    if functions -q fast-shell-deactivate
        fast-shell-deactivate
    else if set -q FAST_SHELL_HOME
        while set -l idx (contains -i -- "$FAST_SHELL_HOME/bin" $PATH)
            set -e PATH[$idx]
        end
    end

    # 元に戻す。引数 nondestructive (Python venv の activate.fish が既存の deactivate を呼ぶときの形) の
    # 場合は何もしない (venv と同時に使うため)。
    function fast-shell-deactivate --description "Disable fast-shell in this shell"
        if test "$argv[1]" = nondestructive
            return 0
        end
        if set -q FAST_SHELL_HOME
            while set -l idx (contains -i -- "$FAST_SHELL_HOME/bin" $PATH)
                set -e PATH[$idx]
            end
            set -e FAST_SHELL_HOME
        end
        if functions -q _fast_shell_old_fish_prompt
            functions -e fish_prompt
            functions -c _fast_shell_old_fish_prompt fish_prompt
            functions -e _fast_shell_old_fish_prompt
        else if functions -q fish_prompt; and string match -q '*_fast_shell_old_fish_prompt*' -- (functions fish_prompt)
            # 元のプロンプトが失われた fast-shell のプロンプト (venv の deactivate が戻したもの等) は
            # fish のプロンプトの関数ファイル (ユーザーのものがあればそれ) に戻す
            functions -e fish_prompt
            # 関数の検索パスの先頭から探す (ユーザーの ~/.config/fish/functions を既定のものより優先する)
            for d in $fish_function_path
                if test -f $d/fish_prompt.fish
                    source $d/fish_prompt.fish
                    break
                end
            end
        end
        # deactivate は自分が定義したもの (venv 等に上書きされていないもの) だけを消す
        if functions -q deactivate; and string match -q '*fast-shell-deactivate*' -- (functions deactivate)
            functions -e deactivate
        end
        functions -e fast-shell-deactivate
    end

    # 同じフォルダが PATH の途中に残っていれば取り除いてから先頭に追加する
    while set -l idx (contains -i -- "$_fast_shell_root/bin" $PATH)
        set -e PATH[$idx]
    end
    set -gx PATH "$_fast_shell_root/bin" $PATH
    set -gx FAST_SHELL_HOME $_fast_shell_root

    if test -z "$FAST_SHELL_DISABLE_PROMPT"; and functions -q fish_prompt
        # 今のプロンプトが fast-shell のもの (venv の deactivate が戻したもの等) なら、元のものとして
        # 保存すると自分自身を呼び続けるため、fish のプロンプトの関数ファイル (ユーザーのものがあればそれ) を元のものとする
        if string match -q '*_fast_shell_old_fish_prompt*' -- (functions fish_prompt)
            functions -e fish_prompt
            # 関数の検索パスの先頭から探す (ユーザーの ~/.config/fish/functions を既定のものより優先する)
            for d in $fish_function_path
                if test -f $d/fish_prompt.fish
                    source $d/fish_prompt.fish
                    break
                end
            end
        end
        if functions -q fish_prompt
            functions -c fish_prompt _fast_shell_old_fish_prompt
        end
        function fish_prompt
            # 元のプロンプトが直前のコマンドの終了状態を表示できるように戻してから呼ぶ
            set -l old_status $status
            printf '(fast-shell) '
            # 元のプロンプトが無い場合 (venv と組み合わせて有効化と同じ順で無効にした場合等) も失敗しない
            if functions -q _fast_shell_old_fish_prompt
                echo "exit $old_status" | source
                _fast_shell_old_fish_prompt
            end
        end
    end

    # deactivate は Python venv 等も定義するため、他で定義済みなら上書きしない
    if not functions -q deactivate
        function deactivate --description "Disable fast-shell in this shell"
            fast-shell-deactivate $argv
        end
    end
end
