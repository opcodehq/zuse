# Context: On the chip of a key pasted into the message box, before it is sent.
pasted_keys-chip_waiting = 不会出现在聊天中。智能体通过私密文件获取。

# Context: On the chip of a pasted key after it was sent.
pasted_keys-chip_sent = 在私密文件中保留 24 小时。

# Context: On the chip of a pasted key in a draft after a restart.
pasted_keys-chip_gone = 此密钥已不在内存中。请重新粘贴。

# Context: Button on the chip of a pasted key that turns it back into the pasted text.
pasted_keys-paste_as_text = 粘贴为文本

# Context: A message was not sent because a pasted key was lost in a restart. $name is a variable name such as OPENAI_API_KEY.
pasted_keys-gone = { $name } 已不在内存中。请重新粘贴或移除它的标签。

# Context: A message with a pasted key was not sent because the computer runs an older Zuse. Paste as text is the button on the chip.
pasted_keys-needs_update = 请更新运行此聊天的电脑上的 Zuse，或在标签上选择“粘贴为文本”。

# Context: A message with a pasted key was not sent because a new cloud chat has no computer yet.
pasted_keys-needs_computer = 还没有电脑运行此聊天。请先发送不含密钥的消息，等智能体开始工作后再粘贴。

# Context: The computer could not store a pasted key. $reason is a sentence that says why.
pasted_keys-failed = 密钥未发送。{ $reason }
