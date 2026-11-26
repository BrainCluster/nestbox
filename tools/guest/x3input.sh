# Card X3: how the guest sees the input device, and who has the focus.
dumpsys input | grep -A12 'nestbox-input' | head -30
dumpsys input | grep -E 'KeyboardType|Keyboard' | head
dumpsys window windows | grep mCurrentFocus
logcat -d -s NestboxText:I | tail -3
logcat -d | grep -iE 'keyboard|KeyCharacterMap|keylayout' | tail -10
