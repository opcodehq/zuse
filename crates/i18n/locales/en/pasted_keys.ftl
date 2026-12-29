# Context: On the chip of a key pasted into the message box, before it is sent.
pasted_keys-chip_waiting = Stays out of the chat. The agent gets it in a private file.

# Context: On the chip of a pasted key after it was sent.
pasted_keys-chip_sent = In a private file for 24 hours.

# Context: On the chip of a pasted key in a draft after a restart.
pasted_keys-chip_gone = This key is no longer in memory. Paste it again.

# Context: Button on the chip of a pasted key that turns it back into the pasted text.
pasted_keys-paste_as_text = Paste as text

# Context: A message was not sent because a pasted key was lost in a restart. $name is a variable name such as OPENAI_API_KEY.
pasted_keys-gone = { $name } is no longer in memory. Paste it again or remove its chip.

# Context: A message with a pasted key was not sent because the computer runs an older Zuse. Paste as text is the button on the chip.
pasted_keys-needs_update = Update Zuse on the computer that runs this chat, or choose Paste as text on the chip.

# Context: A message with a pasted key was not sent because a new cloud chat has no computer yet.
pasted_keys-needs_computer = No computer runs this chat yet. Send the message without the key, then paste it once the agent works.

# Context: The computer could not store a pasted key. $reason is a sentence that says why.
pasted_keys-failed = The key wasn't sent. { $reason }
