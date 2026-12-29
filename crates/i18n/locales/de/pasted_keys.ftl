# Context: On the chip of a key pasted into the message box, before it is sent.
pasted_keys-chip_waiting = Bleibt aus dem Chat heraus. Der Agent bekommt ihn in einer privaten Datei.

# Context: On the chip of a pasted key after it was sent.
pasted_keys-chip_sent = 24 Stunden lang in einer privaten Datei.

# Context: On the chip of a pasted key in a draft after a restart.
pasted_keys-chip_gone = Dieser Schlüssel ist nicht mehr im Speicher. Füge ihn erneut ein.

# Context: Button on the chip of a pasted key that turns it back into the pasted text.
pasted_keys-paste_as_text = Als Text einfügen

# Context: A message was not sent because a pasted key was lost in a restart. $name is a variable name such as OPENAI_API_KEY.
pasted_keys-gone = { $name } ist nicht mehr im Speicher. Füge ihn erneut ein oder entferne den Chip.

# Context: A message with a pasted key was not sent because the computer runs an older Zuse. Paste as text is the button on the chip.
pasted_keys-needs_update = Aktualisiere Zuse auf dem Computer, der diesen Chat ausführt, oder wähle auf dem Chip Als Text einfügen.

# Context: A message with a pasted key was not sent because a new cloud chat has no computer yet.
pasted_keys-needs_computer = Noch führt kein Computer diesen Chat aus. Sende die Nachricht ohne den Schlüssel und füge ihn ein, sobald der Agent arbeitet.

# Context: The computer could not store a pasted key. $reason is a sentence that says why.
pasted_keys-failed = Der Schlüssel wurde nicht gesendet. { $reason }
