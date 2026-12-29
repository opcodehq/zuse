# Context: Under a key field that holds a 1Password reference, before it is checked.
secrets-reference_idle = 필요할 때 1Password에서 읽으며 저장하지 않습니다.

# Context: Under a key field that holds a 1Password reference: button that tries to read it.
secrets-reference_check = 확인

# Context: Under a key field that holds a 1Password reference: 1Password may be asking the person to approve.
secrets-reference_checking = 1Password에 요청 중입니다. 승인 요청이 나타나면 승인하세요.

# Context: Under a key field that holds a 1Password reference: the check worked.
secrets-reference_found = 1Password에서 찾았습니다.

# Context: A saved key. $reference (string): the 1Password reference, such as op://vault/item/field.
secrets-reference_saved = 1Password에서: { $reference }

# Context: Under a key field that holds a 1Password reference: the selected computer runs an older version.
secrets-reference_outdated = 1Password 참조를 사용하려면 이 컴퓨터의 Zuse를 업데이트하세요.

# Context: Adding a model endpoint whose key is a 1Password reference: why Use in Zuse Cloud is off.
secrets-reference_local = 1Password 참조는 이 컴퓨터에서만 작동합니다

# Context: 1Password reference check failed: the text isn't a reference.
secrets-problem_malformed = 참조는 op://vault/item/field 형식으로 입력하세요. 이름에 특수 문자가 있으면 ID를 사용하세요.

# Context: 1Password reference check failed. op is the name of the tool.
secrets-problem_not_installed = 에이전트의 컴퓨터에 1Password 명령줄 도구(op)가 설치되어 있지 않습니다.

# Context: 1Password reference check failed.
secrets-problem_locked = 1Password가 잠겨 있습니다. 에이전트의 컴퓨터에서 잠금을 해제하세요.

# Context: 1Password reference check failed.
secrets-problem_signed_out = 1Password 명령줄 도구가 로그인되어 있지 않습니다. 1Password 앱에서 연동을 켜거나 서비스 계정 토큰을 설정하세요.

# Context: 1Password reference check failed: 1Password can't tell which account to use.
secrets-problem_several_accounts = 여러 1Password 계정이 로그인되어 있습니다. 참조 끝에 ?account=와 계정의 로그인 주소를 붙이세요.

# Context: 1Password reference check failed.
secrets-problem_no_access = 이 1Password 계정은 해당 항목을 읽을 권한이 없습니다.

# Context: 1Password reference check failed.
secrets-problem_not_found = 이 1Password 계정에 해당 보관함, 항목 또는 필드가 없습니다.

# Context: 1Password reference check failed.
secrets-problem_empty = 해당 1Password 필드가 비어 있습니다.

# Context: 1Password reference check failed.
secrets-problem_timed_out = 1Password가 응답하지 않았습니다. 에이전트의 컴퓨터에서 요청을 승인하고 다시 시도하세요.

# Context: 1Password reference check failed for a reason Zuse doesn't know.
secrets-problem_failed = 1Password가 해당 참조를 읽지 못했습니다.
