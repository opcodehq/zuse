# Context: On the chip of a key pasted into the message box, before it is sent.
pasted_keys-chip_waiting = 不會出現在聊天中。代理程式會透過私密檔案取得。

# Context: On the chip of a pasted key after it was sent.
pasted_keys-chip_sent = 在私密檔案中保留 24 小時。

# Context: On the chip of a pasted key in a draft after a restart.
pasted_keys-chip_gone = 此金鑰已不在記憶體中。請重新貼上。

# Context: Button on the chip of a pasted key that turns it back into the pasted text.
pasted_keys-paste_as_text = 貼上為文字

# Context: A message was not sent because a pasted key was lost in a restart. $name is a variable name such as OPENAI_API_KEY.
pasted_keys-gone = { $name } 已不在記憶體中。請重新貼上或移除它的標籤。

# Context: A message with a pasted key was not sent because the computer runs an older Zuse. Paste as text is the button on the chip.
pasted_keys-needs_update = 請更新執行此聊天的電腦上的 Zuse，或在標籤上選擇「貼上為文字」。

# Context: A message with a pasted key was not sent because a new cloud chat has no computer yet.
pasted_keys-needs_computer = 還沒有電腦執行此聊天。請先傳送不含金鑰的訊息，等代理程式開始工作後再貼上。

# Context: The computer could not store a pasted key. $reason is a sentence that says why.
pasted_keys-failed = 金鑰未傳送。{ $reason }
