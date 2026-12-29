# Context: On the chip of a key pasted into the message box, before it is sent.
pasted_keys-chip_waiting = 채팅에 남지 않습니다. 에이전트는 비공개 파일로 받습니다.

# Context: On the chip of a pasted key after it was sent.
pasted_keys-chip_sent = 24시간 동안 비공개 파일에 보관됩니다.

# Context: On the chip of a pasted key in a draft after a restart.
pasted_keys-chip_gone = 이 키는 더 이상 메모리에 없습니다. 다시 붙여 넣으세요.

# Context: Button on the chip of a pasted key that turns it back into the pasted text.
pasted_keys-paste_as_text = 텍스트로 붙여넣기

# Context: A message was not sent because a pasted key was lost in a restart. $name is a variable name such as OPENAI_API_KEY.
pasted_keys-gone = { $name }이(가) 더 이상 메모리에 없습니다. 다시 붙여 넣거나 칩을 삭제하세요.

# Context: A message with a pasted key was not sent because the computer runs an older Zuse. Paste as text is the button on the chip.
pasted_keys-needs_update = 이 채팅을 실행하는 컴퓨터의 Zuse를 업데이트하거나 칩에서 텍스트로 붙여넣기를 선택하세요.

# Context: A message with a pasted key was not sent because a new cloud chat has no computer yet.
pasted_keys-needs_computer = 아직 이 채팅을 실행하는 컴퓨터가 없습니다. 키 없이 메시지를 보내고 에이전트가 작업을 시작하면 붙여 넣으세요.

# Context: The computer could not store a pasted key. $reason is a sentence that says why.
pasted_keys-failed = 키를 보내지 못했습니다. { $reason }
