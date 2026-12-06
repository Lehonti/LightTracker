# Print an optspec for argparse to handle cmd's options that are independent of any subcommand.
function __fish_lighttracker_global_optspecs
    string join \n h/help version n/dry-run format= color= v/verbose q/quiet
end

function __fish_lighttracker_needs_command
    # Figure out if the current invocation already has a command.
    set -l cmd (commandline -opc)
    set -e cmd[1]
    argparse -s (__fish_lighttracker_global_optspecs) -- $cmd 2>/dev/null
    or return
    if set -q argv[1]
        # Also print the command, so this can be used to figure out what it is.
        echo $argv[1]
        return 1
    end
    return 0
end

function __fish_lighttracker_using_subcommand
    set -l cmd (__fish_lighttracker_needs_command)
    test -z "$cmd"
    and return 1
    contains -- $cmd[1] $argv
end

complete -c lighttracker -n "__fish_lighttracker_needs_command" -l format -d 'Output format: plain|json|jsonl' -r -f -a "plain\t''
json\t''
jsonl\t''"
complete -c lighttracker -n "__fish_lighttracker_needs_command" -l color -d 'Color: auto|always|never (honors NO_COLOR)' -r -f -a "auto\t''
always\t''
never\t''"
complete -c lighttracker -n "__fish_lighttracker_needs_command" -s h -l help -d 'Print help for the tool or a command'
complete -c lighttracker -n "__fish_lighttracker_needs_command" -l version -d 'Print tool version, schema version, and build info'
complete -c lighttracker -n "__fish_lighttracker_needs_command" -s n -l dry-run -d 'Show what would happen without writing or playing'
complete -c lighttracker -n "__fish_lighttracker_needs_command" -s v -l verbose -d 'Show extra detail on diagnostic stream (conflicts with -q)'
complete -c lighttracker -n "__fish_lighttracker_needs_command" -s q -l quiet -d 'Hide progress chatter (conflicts with -v)'
complete -c lighttracker -n "__fish_lighttracker_needs_command" -f -a "info" -d 'Show a song\'s title, length, channels, instruments, warnings'
complete -c lighttracker -n "__fish_lighttracker_needs_command" -f -a "check" -d 'Check module files for errors (and an export, with --to)'
complete -c lighttracker -n "__fish_lighttracker_needs_command" -f -a "render" -d 'Turn modules into WAV, FLAC, MP3, or Ogg Vorbis files'
complete -c lighttracker -n "__fish_lighttracker_needs_command" -f -a "play" -d 'Play each module once (no looping) through your default audio output'
complete -c lighttracker -n "__fish_lighttracker_needs_command" -f -a "help" -d 'Show help or search commands and diagnostic IDs by keyword'
complete -c lighttracker -n "__fish_lighttracker_needs_command" -f -a "explain" -d 'Explain one diagnostic ID and how to fix it'
complete -c lighttracker -n "__fish_lighttracker_needs_command" -f -a "describe" -d 'Print this overview (or full machine schema with --format json)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand info" -l files-from -d 'Read input paths from file or \'-\' (newline or NUL with --null)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand info" -l jobs -d 'Parallel worker jobs (>= 1; output keeps input order)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand info" -s o -l output -d 'Write output to PATH or \'-\' (conflicts with --into)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand info" -l play-as -d 'Compatibility rules when reading files: tracker|openmpt' -r -f -a "tracker\t''
openmpt\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand info" -l format -d 'Output format: plain|json|jsonl' -r -f -a "plain\t''
json\t''
jsonl\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand info" -l color -d 'Color: auto|always|never (honors NO_COLOR)' -r -f -a "auto\t''
always\t''
never\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand info" -l progress -d 'Emit progress updates even when not attached to a terminal'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand info" -l null -d 'Split --files-from entries on NUL bytes'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand info" -l overwrite -d 'Allow displacing an occupied output file (trashed if available)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand info" -s h -l help -d 'Print help for the tool or a command'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand info" -l version -d 'Print tool version, schema version, and build info'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand info" -s n -l dry-run -d 'Show what would happen without writing or playing'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand info" -s v -l verbose -d 'Show extra detail on diagnostic stream (conflicts with -q)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand info" -s q -l quiet -d 'Hide progress chatter (conflicts with -v)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -l files-from -d 'Read input paths from file or \'-\' (newline or NUL with --null)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -l jobs -d 'Parallel worker jobs (>= 1; output keeps input order)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -l fail-on -d 'Minimum finding severity that fails check: error|warning' -r -f -a "error\t''
warning\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -l to -d 'Export format: wav|flac|mp3|ogg (render: from --output, else wav)' -r -f -a "wav\t''
flac\t''
mp3\t''
ogg\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -s o -l output -d 'Write output to PATH or \'-\' (conflicts with --into)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -l rate -d 'Sample rate in Hz (1..=1073741823, as the format allows; default 48000)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -l play-as -d 'Compatibility rules when reading files: tracker|openmpt' -r -f -a "tracker\t''
openmpt\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -l format -d 'Output format: plain|json|jsonl' -r -f -a "plain\t''
json\t''
jsonl\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -l color -d 'Color: auto|always|never (honors NO_COLOR)' -r -f -a "auto\t''
always\t''
never\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -l progress -d 'Emit progress updates even when not attached to a terminal'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -l null -d 'Split --files-from entries on NUL bytes'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -l overwrite -d 'Allow displacing an occupied output file (trashed if available)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -s h -l help -d 'Print help for the tool or a command'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -l version -d 'Print tool version, schema version, and build info'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -s n -l dry-run -d 'Show what would happen without writing or playing'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -s v -l verbose -d 'Show extra detail on diagnostic stream (conflicts with -q)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand check" -s q -l quiet -d 'Hide progress chatter (conflicts with -v)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l files-from -d 'Read input paths from file or \'-\' (newline or NUL with --null)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l jobs -d 'Parallel worker jobs (>= 1; output keeps input order)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l to -d 'Export format: wav|flac|mp3|ogg (render: from --output, else wav)' -r -f -a "wav\t''
flac\t''
mp3\t''
ogg\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -s o -l output -d 'Write output to PATH or \'-\' (conflicts with --into)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l into -d 'Directory receiving one audio file per input (conflicts with --output)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l rate -d 'Sample rate in Hz (1..=1073741823, as the format allows; default 48000)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l mute -d 'Silence 1-based channel number (1..=64; repeatable)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l stereo-separation -d 'Stereo separation percentage in 0..=200 (default 100)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l song -d 'Song of each file, counted from 1 (a file may hold several)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l interpolation -d 'How samples are read: none|linear|cubic' -r -f -a "none\t''
linear\t''
cubic\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l mod-filter -d 'MOD output filter: off|a500|a1200' -r -f -a "off\t''
a500\t''
a1200\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l play-as -d 'Compatibility rules when reading files: tracker|openmpt' -r -f -a "tracker\t''
openmpt\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l seed -d 'TPDF dither seed of WAV and FLAC (1..=4294967295)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l format -d 'Output format: plain|json|jsonl' -r -f -a "plain\t''
json\t''
jsonl\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l color -d 'Color: auto|always|never (honors NO_COLOR)' -r -f -a "auto\t''
always\t''
never\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l progress -d 'Emit progress updates even when not attached to a terminal'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l null -d 'Split --files-from entries on NUL bytes'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l overwrite -d 'Allow displacing an occupied output file (trashed if available)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -s h -l help -d 'Print help for the tool or a command'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -l version -d 'Print tool version, schema version, and build info'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -s n -l dry-run -d 'Show what would happen without writing or playing'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -s v -l verbose -d 'Show extra detail on diagnostic stream (conflicts with -q)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand render" -s q -l quiet -d 'Hide progress chatter (conflicts with -v)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand play" -l files-from -d 'Read input paths from file or \'-\' (newline or NUL with --null)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand play" -l mute -d 'Silence 1-based channel number (1..=64; repeatable)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand play" -l stereo-separation -d 'Stereo separation percentage in 0..=200 (default 100)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand play" -l song -d 'Song of each file, counted from 1 (a file may hold several)' -r
complete -c lighttracker -n "__fish_lighttracker_using_subcommand play" -l interpolation -d 'How samples are read: none|linear|cubic' -r -f -a "none\t''
linear\t''
cubic\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand play" -l mod-filter -d 'MOD output filter: off|a500|a1200' -r -f -a "off\t''
a500\t''
a1200\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand play" -l play-as -d 'Compatibility rules when reading files: tracker|openmpt' -r -f -a "tracker\t''
openmpt\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand play" -l format -d 'Output format: plain|json|jsonl' -r -f -a "plain\t''
json\t''
jsonl\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand play" -l color -d 'Color: auto|always|never (honors NO_COLOR)' -r -f -a "auto\t''
always\t''
never\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand play" -l progress -d 'Emit progress updates even when not attached to a terminal'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand play" -l null -d 'Split --files-from entries on NUL bytes'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand play" -s h -l help -d 'Print help for the tool or a command'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand play" -l version -d 'Print tool version, schema version, and build info'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand play" -s n -l dry-run -d 'Show what would happen without writing or playing'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand play" -s v -l verbose -d 'Show extra detail on diagnostic stream (conflicts with -q)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand play" -s q -l quiet -d 'Hide progress chatter (conflicts with -v)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand help" -l format -d 'Output format: plain|json|jsonl' -r -f -a "plain\t''
json\t''
jsonl\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand help" -l color -d 'Color: auto|always|never (honors NO_COLOR)' -r -f -a "auto\t''
always\t''
never\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand help" -s h -l help -d 'Print help for the tool or a command'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand help" -l version -d 'Print tool version, schema version, and build info'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand help" -s n -l dry-run -d 'Show what would happen without writing or playing'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand help" -s v -l verbose -d 'Show extra detail on diagnostic stream (conflicts with -q)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand help" -s q -l quiet -d 'Hide progress chatter (conflicts with -v)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand explain" -l format -d 'Output format: plain|json|jsonl' -r -f -a "plain\t''
json\t''
jsonl\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand explain" -l color -d 'Color: auto|always|never (honors NO_COLOR)' -r -f -a "auto\t''
always\t''
never\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand explain" -s h -l help -d 'Print help for the tool or a command'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand explain" -l version -d 'Print tool version, schema version, and build info'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand explain" -s n -l dry-run -d 'Show what would happen without writing or playing'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand explain" -s v -l verbose -d 'Show extra detail on diagnostic stream (conflicts with -q)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand explain" -s q -l quiet -d 'Hide progress chatter (conflicts with -v)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand describe" -l format -d 'Output format: plain|json|jsonl' -r -f -a "plain\t''
json\t''
jsonl\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand describe" -l color -d 'Color: auto|always|never (honors NO_COLOR)' -r -f -a "auto\t''
always\t''
never\t''"
complete -c lighttracker -n "__fish_lighttracker_using_subcommand describe" -s h -l help -d 'Print help for the tool or a command'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand describe" -l version -d 'Print tool version, schema version, and build info'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand describe" -s n -l dry-run -d 'Show what would happen without writing or playing'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand describe" -s v -l verbose -d 'Show extra detail on diagnostic stream (conflicts with -q)'
complete -c lighttracker -n "__fish_lighttracker_using_subcommand describe" -s q -l quiet -d 'Hide progress chatter (conflicts with -v)'
