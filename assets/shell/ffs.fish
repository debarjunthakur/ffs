# ffs shell integration for fish (OSC 133 and 7).

function __ffs_folder --on-variable PWD
    printf '\e]7;file://%s\a' (string escape --style=url -- $PWD)
end
__ffs_folder

if string match -qr '^[0-3]\.' -- $version
    functions -c fish_prompt __ffs_prompt
    function fish_prompt
        printf '\e]133;A\a'
        __ffs_prompt
        printf '\e]133;B\a'
    end
    function __ffs_run --on-event fish_preexec
        printf '\e]133;C;cmdline_url=%s\a' (string escape --style=url -- "$argv")
    end
    function __ffs_done --on-event fish_postexec
        printf '\e]133;D;%s\a' $status
    end
end
