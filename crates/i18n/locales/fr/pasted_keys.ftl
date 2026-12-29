# Context: On the chip of a key pasted into the message box, before it is sent.
pasted_keys-chip_waiting = Reste hors du chat. L'agent la reçoit dans un fichier privé.

# Context: On the chip of a pasted key after it was sent.
pasted_keys-chip_sent = Dans un fichier privé pendant 24 heures.

# Context: On the chip of a pasted key in a draft after a restart.
pasted_keys-chip_gone = Cette clé n'est plus en mémoire. Collez-la de nouveau.

# Context: Button on the chip of a pasted key that turns it back into the pasted text.
pasted_keys-paste_as_text = Coller comme texte

# Context: A message was not sent because a pasted key was lost in a restart. $name is a variable name such as OPENAI_API_KEY.
pasted_keys-gone = { $name } n'est plus en mémoire. Collez de nouveau la clé ou retirez sa pastille.

# Context: A message with a pasted key was not sent because the computer runs an older Zuse. Paste as text is the button on the chip.
pasted_keys-needs_update = Mettez à jour Zuse sur l'ordinateur qui exécute ce chat, ou choisissez Coller comme texte sur la pastille.

# Context: A message with a pasted key was not sent because a new cloud chat has no computer yet.
pasted_keys-needs_computer = Aucun ordinateur n'exécute encore ce chat. Envoyez le message sans la clé, puis collez-la dès que l'agent travaille.

# Context: The computer could not store a pasted key. $reason is a sentence that says why.
pasted_keys-failed = La clé n'a pas été envoyée. { $reason }
