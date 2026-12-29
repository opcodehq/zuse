# Context: Under a key field that holds a 1Password reference, before it is checked.
secrets-reference_idle = 必要なときに 1Password から読み取り、保存しません。

# Context: Under a key field that holds a 1Password reference: button that tries to read it.
secrets-reference_check = 確認

# Context: Under a key field that holds a 1Password reference: 1Password may be asking the person to approve.
secrets-reference_checking = 1Password に問い合わせています。承認の画面が出たら許可してください。

# Context: Under a key field that holds a 1Password reference: the check worked.
secrets-reference_found = 1Password で見つかりました。

# Context: A saved key. $reference (string): the 1Password reference, such as op://vault/item/field.
secrets-reference_saved = 1Password から: { $reference }

# Context: Under a key field that holds a 1Password reference: the selected computer runs an older version.
secrets-reference_outdated = 1Password の参照を使うには、このコンピュータの Zuse を更新してください。

# Context: Adding a model endpoint whose key is a 1Password reference: why Use in Zuse Cloud is off.
secrets-reference_local = 1Password の参照はこのコンピュータでのみ使えます

# Context: 1Password reference check failed: the text isn't a reference.
secrets-problem_malformed = 参照は op://vault/item/field の形で入力してください。名前に特殊文字がある場合は ID を使ってください。

# Context: 1Password reference check failed. op is the name of the tool.
secrets-problem_not_installed = エージェントのコンピュータに 1Password のコマンドラインツール (op) がインストールされていません。

# Context: 1Password reference check failed.
secrets-problem_locked = 1Password がロックされています。エージェントのコンピュータでロックを解除してください。

# Context: 1Password reference check failed.
secrets-problem_signed_out = 1Password のコマンドラインツールがサインインしていません。1Password アプリで連携をオンにするか、サービスアカウントトークンを設定してください。

# Context: 1Password reference check failed: 1Password can't tell which account to use.
secrets-problem_several_accounts = 複数の 1Password アカウントがサインインしています。参照の末尾に ?account= とアカウントのサインインアドレスを付けてください。

# Context: 1Password reference check failed.
secrets-problem_no_access = この 1Password アカウントにはその項目を読み取る権限がありません。

# Context: 1Password reference check failed.
secrets-problem_not_found = この 1Password アカウントにその保管庫、項目、フィールドはありません。

# Context: 1Password reference check failed.
secrets-problem_empty = その 1Password フィールドは空です。

# Context: 1Password reference check failed.
secrets-problem_timed_out = 1Password が応答しませんでした。エージェントのコンピュータで承認して、もう一度お試しください。

# Context: 1Password reference check failed for a reason Zuse doesn't know.
secrets-problem_failed = 1Password がその参照を読み取れませんでした。
