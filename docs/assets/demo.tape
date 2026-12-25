# Records docs/assets/demo.gif with https://github.com/charmbracelet/vhs.
# Run it in a directory that holds LocalSend.apk, the APK scripts/fetch-real-snapshot.sh
# downloads, with flutterdec on PATH: vhs /path/to/docs/assets/demo.tape
Output demo.gif

Set Shell bash
Set FontSize 16
Set Width 1400
Set Height 960
Set Padding 24
Set Theme "Catppuccin Mocha"
Set TypingSpeed 35ms
Set Framerate 20

Env PS1 "$ "

Hide
Type "rm -rf out; clear"
Enter
Sleep 500ms
Show

Type "flutterdec decompile LocalSend.apk -o out"
Enter
Wait+Line@60s /^\$$/
Sleep 2s

Type "ls out/lib out/lib/util"
Enter
Sleep 2500ms

Type "flutterdec functions out --library user_agent"
Enter
Sleep 2500ms

Ctrl+L
Type "flutterdec show out id:181308"
Enter
Sleep 6s
