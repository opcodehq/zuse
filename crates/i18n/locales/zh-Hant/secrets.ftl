# Context: Under a key field that holds a 1Password reference, before it is checked.
secrets-reference_idle = 需要時從 1Password 讀取，絕不儲存。

# Context: Under a key field that holds a 1Password reference: button that tries to read it.
secrets-reference_check = 檢查

# Context: Under a key field that holds a 1Password reference: 1Password may be asking the person to approve.
secrets-reference_checking = 正在詢問 1Password。如果出現請求，請核准。

# Context: Under a key field that holds a 1Password reference: the check worked.
secrets-reference_found = 已在 1Password 中找到。

# Context: A saved key. $reference (string): the 1Password reference, such as op://vault/item/field.
secrets-reference_saved = 來自 1Password：{ $reference }

# Context: Under a key field that holds a 1Password reference: the selected computer runs an older version.
secrets-reference_outdated = 請更新這台電腦上的 Zuse 以使用 1Password 參照。

# Context: Adding a model endpoint whose key is a 1Password reference: why Use in Zuse Cloud is off.
secrets-reference_local = 1Password 參照只能在這台電腦上使用

# Context: 1Password reference check failed: the text isn't a reference.
secrets-problem_malformed = 請將參照寫成 op://vault/item/field。如果名稱含有特殊字元，請使用 ID。

# Context: 1Password reference check failed. op is the name of the tool.
secrets-problem_not_installed = 代理程式所在的電腦上未安裝 1Password 命令列工具 (op)。

# Context: 1Password reference check failed.
secrets-problem_locked = 1Password 已鎖定。請在代理程式所在的電腦上解鎖。

# Context: 1Password reference check failed.
secrets-problem_signed_out = 1Password 命令列工具未登入。請在 1Password 應用程式中開啟整合，或設定服務帳號權杖。

# Context: 1Password reference check failed: 1Password can't tell which account to use.
secrets-problem_several_accounts = 已登入多個 1Password 帳號。請在參照末尾加上 ?account= 和該帳號的登入位址。

# Context: 1Password reference check failed.
secrets-problem_no_access = 此 1Password 帳號無權讀取該項目。

# Context: 1Password reference check failed.
secrets-problem_not_found = 此 1Password 帳號中沒有該保管庫、項目或欄位。

# Context: 1Password reference check failed.
secrets-problem_empty = 該 1Password 欄位是空的。

# Context: 1Password reference check failed.
secrets-problem_timed_out = 1Password 未回應。請在代理程式所在的電腦上核准請求，然後再試一次。

# Context: 1Password reference check failed for a reason Zuse doesn't know.
secrets-problem_failed = 1Password 無法讀取該參照。
