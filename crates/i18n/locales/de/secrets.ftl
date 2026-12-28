# Context: Under a key field that holds a 1Password reference, before it is checked.
secrets-reference_idle = Wird bei Bedarf aus 1Password gelesen und nie gespeichert.

# Context: Under a key field that holds a 1Password reference: button that tries to read it.
secrets-reference_check = Prüfen

# Context: Under a key field that holds a 1Password reference: 1Password may be asking the person to approve.
secrets-reference_checking = 1Password wird gefragt. Bestätige die Anfrage, falls sie erscheint.

# Context: Under a key field that holds a 1Password reference: the check worked.
secrets-reference_found = In 1Password gefunden.

# Context: A saved key. $reference (string): the 1Password reference, such as op://vault/item/field.
secrets-reference_saved = Aus 1Password: { $reference }

# Context: Under a key field that holds a 1Password reference: the selected computer runs an older version.
secrets-reference_outdated = Aktualisiere Zuse auf diesem Computer, um 1Password-Verweise zu verwenden.

# Context: Adding a model endpoint whose key is a 1Password reference: why Use in Zuse Cloud is off.
secrets-reference_local = 1Password-Verweise funktionieren nur auf diesem Computer

# Context: 1Password reference check failed: the text isn't a reference.
secrets-problem_malformed = Schreibe den Verweis als op://vault/item/field. Verwende bei Namen mit Sonderzeichen die ID.

# Context: 1Password reference check failed. op is the name of the tool.
secrets-problem_not_installed = Das Befehlszeilenprogramm von 1Password (op) ist auf dem Computer des Agenten nicht installiert.

# Context: 1Password reference check failed.
secrets-problem_locked = 1Password ist gesperrt. Entsperre es auf dem Computer des Agenten.

# Context: 1Password reference check failed.
secrets-problem_signed_out = Das Befehlszeilenprogramm von 1Password ist nicht angemeldet. Schalte die Integration in der 1Password-App ein oder lege ein Dienstkonto-Token fest.

# Context: 1Password reference check failed: 1Password can't tell which account to use.
secrets-problem_several_accounts = Mehrere 1Password-Konten sind angemeldet. Hänge ?account= und die Anmeldeadresse des Kontos an den Verweis an.

# Context: 1Password reference check failed.
secrets-problem_no_access = Dieses 1Password-Konto darf diesen Eintrag nicht lesen.

# Context: 1Password reference check failed.
secrets-problem_not_found = Dieses 1Password-Konto hat keinen solchen Tresor, Eintrag oder kein solches Feld.

# Context: 1Password reference check failed.
secrets-problem_empty = Dieses 1Password-Feld ist leer.

# Context: 1Password reference check failed.
secrets-problem_timed_out = 1Password hat nicht geantwortet. Bestätige die Anfrage auf dem Computer des Agenten und versuche es erneut.

# Context: 1Password reference check failed for a reason Zuse doesn't know.
secrets-problem_failed = 1Password konnte diesen Verweis nicht lesen.
