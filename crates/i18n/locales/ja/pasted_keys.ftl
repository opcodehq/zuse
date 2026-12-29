# Context: On the chip of a key pasted into the message box, before it is sent.
pasted_keys-chip_waiting = チャットには残りません。エージェントには非公開ファイルで渡します。

# Context: On the chip of a pasted key after it was sent.
pasted_keys-chip_sent = 24 時間、非公開ファイルに保存されます。

# Context: On the chip of a pasted key in a draft after a restart.
pasted_keys-chip_gone = このキーはメモリに残っていません。もう一度貼り付けてください。

# Context: Button on the chip of a pasted key that turns it back into the pasted text.
pasted_keys-paste_as_text = テキストとして貼り付け

# Context: A message was not sent because a pasted key was lost in a restart. $name is a variable name such as OPENAI_API_KEY.
pasted_keys-gone = { $name } はメモリに残っていません。もう一度貼り付けるか、チップを削除してください。

# Context: A message with a pasted key was not sent because the computer runs an older Zuse. Paste as text is the button on the chip.
pasted_keys-needs_update = このチャットを実行しているコンピューターの Zuse を更新するか、チップの「テキストとして貼り付け」を選んでください。

# Context: A message with a pasted key was not sent because a new cloud chat has no computer yet.
pasted_keys-needs_computer = このチャットを実行するコンピューターがまだありません。キーなしでメッセージを送り、エージェントが動き始めてから貼り付けてください。

# Context: The computer could not store a pasted key. $reason is a sentence that says why.
pasted_keys-failed = キーは送信されませんでした。{ $reason }
