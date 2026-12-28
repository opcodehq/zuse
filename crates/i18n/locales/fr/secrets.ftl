# Context: Under a key field that holds a 1Password reference, before it is checked.
secrets-reference_idle = Lu dans 1Password au besoin, jamais enregistré.

# Context: Under a key field that holds a 1Password reference: button that tries to read it.
secrets-reference_check = Vérifier

# Context: Under a key field that holds a 1Password reference: 1Password may be asking the person to approve.
secrets-reference_checking = Demande envoyée à 1Password. Approuvez-la si elle s'affiche.

# Context: Under a key field that holds a 1Password reference: the check worked.
secrets-reference_found = Trouvé dans 1Password.

# Context: A saved key. $reference (string): the 1Password reference, such as op://vault/item/field.
secrets-reference_saved = Depuis 1Password : { $reference }

# Context: Under a key field that holds a 1Password reference: the selected computer runs an older version.
secrets-reference_outdated = Mettez à jour Zuse sur cet ordinateur pour utiliser les références 1Password.

# Context: Adding a model endpoint whose key is a 1Password reference: why Use in Zuse Cloud is off.
secrets-reference_local = Les références 1Password ne fonctionnent que sur cet ordinateur

# Context: 1Password reference check failed: the text isn't a reference.
secrets-problem_malformed = Écrivez la référence sous la forme op://vault/item/field. Pour les noms avec des caractères spéciaux, utilisez l'identifiant.

# Context: 1Password reference check failed. op is the name of the tool.
secrets-problem_not_installed = L'outil en ligne de commande de 1Password (op) n'est pas installé sur l'ordinateur de l'agent.

# Context: 1Password reference check failed.
secrets-problem_locked = 1Password est verrouillé. Déverrouillez-le sur l'ordinateur de l'agent.

# Context: 1Password reference check failed.
secrets-problem_signed_out = L'outil en ligne de commande de 1Password n'est pas connecté. Activez son intégration dans l'app 1Password ou définissez un jeton de compte de service.

# Context: 1Password reference check failed: 1Password can't tell which account to use.
secrets-problem_several_accounts = Plusieurs comptes 1Password sont connectés. Ajoutez ?account= et l'adresse de connexion du compte à la référence.

# Context: 1Password reference check failed.
secrets-problem_no_access = Ce compte 1Password n'est pas autorisé à lire cet élément.

# Context: 1Password reference check failed.
secrets-problem_not_found = Ce compte 1Password n'a pas ce coffre, cet élément ou ce champ.

# Context: 1Password reference check failed.
secrets-problem_empty = Ce champ 1Password est vide.

# Context: 1Password reference check failed.
secrets-problem_timed_out = 1Password n'a pas répondu. Approuvez la demande sur l'ordinateur de l'agent et réessayez.

# Context: 1Password reference check failed for a reason Zuse doesn't know.
secrets-problem_failed = 1Password n'a pas pu lire cette référence.
