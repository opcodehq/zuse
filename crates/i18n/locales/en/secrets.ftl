# Context: Under a key field that holds a 1Password reference, before it is checked.
secrets-reference_idle = Read from 1Password when needed, never saved.

# Context: Under a key field that holds a 1Password reference: button that tries to read it.
secrets-reference_check = Check

# Context: Under a key field that holds a 1Password reference: 1Password may be asking the person to approve.
secrets-reference_checking = Asking 1Password. Approve the request if it appears.

# Context: Under a key field that holds a 1Password reference: the check worked.
secrets-reference_found = Found in 1Password.

# Context: A saved key. $reference (string): the 1Password reference, such as op://vault/item/field.
secrets-reference_saved = From 1Password: { $reference }

# Context: Under a key field that holds a 1Password reference: the selected computer runs an older version.
secrets-reference_outdated = Update Zuse on this computer to use 1Password references.

# Context: Adding a model endpoint whose key is a 1Password reference: why Use in Zuse Cloud is off.
secrets-reference_local = 1Password references work only on this computer

# Context: 1Password reference check failed: the text isn't a reference.
secrets-problem_malformed = Write the reference as op://vault/item/field. For names with special characters, use the ID.

# Context: 1Password reference check failed. op is the name of the tool.
secrets-problem_not_installed = The 1Password command-line tool (op) isn't installed on the agent's computer.

# Context: 1Password reference check failed.
secrets-problem_locked = 1Password is locked. Unlock it on the agent's computer.

# Context: 1Password reference check failed.
secrets-problem_signed_out = The 1Password command-line tool isn't signed in. Turn on its integration in the 1Password app, or set a service account token.

# Context: 1Password reference check failed: 1Password can't tell which account to use.
secrets-problem_several_accounts = Several 1Password accounts are signed in. Add ?account= and the account's sign-in address to the reference.

# Context: 1Password reference check failed.
secrets-problem_no_access = This 1Password account isn't allowed to read that item.

# Context: 1Password reference check failed.
secrets-problem_not_found = This 1Password account has no such vault, item or field.

# Context: 1Password reference check failed.
secrets-problem_empty = That 1Password field is empty.

# Context: 1Password reference check failed.
secrets-problem_timed_out = 1Password didn't answer. Approve the request on the agent's computer and try again.

# Context: 1Password reference check failed for a reason Zuse doesn't know.
secrets-problem_failed = 1Password couldn't read that reference.
