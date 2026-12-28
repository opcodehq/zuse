# Context: Under a key field that holds a 1Password reference, before it is checked.
secrets-reference_idle = 需要时从 1Password 读取，绝不保存。

# Context: Under a key field that holds a 1Password reference: button that tries to read it.
secrets-reference_check = 检查

# Context: Under a key field that holds a 1Password reference: 1Password may be asking the person to approve.
secrets-reference_checking = 正在询问 1Password。如果出现请求，请批准。

# Context: Under a key field that holds a 1Password reference: the check worked.
secrets-reference_found = 已在 1Password 中找到。

# Context: A saved key. $reference (string): the 1Password reference, such as op://vault/item/field.
secrets-reference_saved = 来自 1Password：{ $reference }

# Context: Under a key field that holds a 1Password reference: the selected computer runs an older version.
secrets-reference_outdated = 请更新这台电脑上的 Zuse 以使用 1Password 引用。

# Context: Adding a model endpoint whose key is a 1Password reference: why Use in Zuse Cloud is off.
secrets-reference_local = 1Password 引用只能在这台电脑上使用

# Context: 1Password reference check failed: the text isn't a reference.
secrets-problem_malformed = 请将引用写成 op://vault/item/field。如果名称含有特殊字符，请使用 ID。

# Context: 1Password reference check failed. op is the name of the tool.
secrets-problem_not_installed = 智能体所在的电脑上未安装 1Password 命令行工具 (op)。

# Context: 1Password reference check failed.
secrets-problem_locked = 1Password 已锁定。请在智能体所在的电脑上解锁。

# Context: 1Password reference check failed.
secrets-problem_signed_out = 1Password 命令行工具未登录。请在 1Password 应用中开启集成，或设置服务账户令牌。

# Context: 1Password reference check failed: 1Password can't tell which account to use.
secrets-problem_several_accounts = 已登录多个 1Password 账户。请在引用末尾加上 ?account= 和该账户的登录地址。

# Context: 1Password reference check failed.
secrets-problem_no_access = 此 1Password 账户无权读取该项目。

# Context: 1Password reference check failed.
secrets-problem_not_found = 此 1Password 账户中没有该保险库、项目或字段。

# Context: 1Password reference check failed.
secrets-problem_empty = 该 1Password 字段为空。

# Context: 1Password reference check failed.
secrets-problem_timed_out = 1Password 未响应。请在智能体所在的电脑上批准请求，然后重试。

# Context: 1Password reference check failed for a reason Zuse doesn't know.
secrets-problem_failed = 1Password 无法读取该引用。
