# Records docs/assets/demo.gif with https://github.com/charmbracelet/vhs.
# Needs flutterdec, fish and bat on PATH. Run it in a directory that holds LocalSend.apk, the APK
# scripts/fetch-real-snapshot.sh downloads: vhs /path/to/docs/assets/demo.tape
Output demo.gif

Set Shell fish
Set FontFamily "JetBrains Mono"
Set FontSize 20
Set LineHeight 1.15
Set Width 1600
Set Height 1140
Set Padding 28
Set Margin 32
Set MarginFill "#d0caca"
Set WindowBar Colorful
Set WindowBarSize 44
Set BorderRadius 14
Set TypingSpeed 40ms
Set Framerate 24
# The colors of docs/assets/flutterdec_logo.png.
Set Theme { "name": "flutterdec", "background": "#1f1a18", "foreground": "#ece5e2", "cursor": "#e8703a", "selection": "#4a403c", "black": "#2b2422", "red": "#ef6a6a", "green": "#9fd3c3", "yellow": "#f0b072", "blue": "#8fc7e0", "magenta": "#f08a7e", "cyan": "#7cc4b0", "white": "#ece5e2", "brightBlack": "#9c8d87", "brightRed": "#ff8a86", "brightGreen": "#b9e6d8", "brightYellow": "#ffc890", "brightBlue": "#aedaf0", "brightMagenta": "#ffa99e", "brightCyan": "#a0dccb", "brightWhite": "#ffffff" }

Env BAT_THEME "ansi"
Env BAT_STYLE "plain"
Env BAT_PAGING "never"

Hide
Type "set fish_autosuggestion_enabled 0; set fish_color_command brmagenta; set fish_color_param normal; set fish_color_option yellow; set fish_color_end brblack"
Enter
Type "function fish_prompt; set_color cyan; echo -n '> '; set_color normal; end"
Enter
Type "rm -rf out; clear"
Enter
Sleep 800ms
Show
Sleep 500ms

Type "flutterdec decompile LocalSend.apk -o out"
Sleep 300ms
Enter
Wait+Line@60s />\s*$/
Sleep 1800ms

Type "ls out/lib/util"
Sleep 300ms
Enter
Sleep 2s

Type "flutterdec functions out --name BmpToPng"
Sleep 300ms
Enter
Sleep 2200ms

Ctrl+L
Type "flutterdec show out id:191937 | bat -l dart"
Sleep 300ms
Enter
Sleep 7s
