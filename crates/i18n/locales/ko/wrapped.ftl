wrapped-title = Wrapped { $year }
wrapped-opening_lead = 에이전트와 함께한 한 해
wrapped-opening_detail = { $from }부터 { $to }까지
wrapped-turns_lead = 에이전트가 실행한 횟수
wrapped-turns_unit =
    { $turns ->
       *[other] 턴
    }
wrapped-turns_detail =
    { $chats ->
       *[other] 채팅 { $chats_text }개
    }, { $days ->
       *[other] { $days_text }일
    }
wrapped-time_lead = 에이전트가 일한 시간
wrapped-time_unit =
    { $hours ->
       *[other] 시간
    }
wrapped-time_detail = 동시에 실행된 턴은 합산합니다. 사용자를 기다린 시간은 제외합니다.
wrapped-models_lead = 가장 많이 사용한 모델
wrapped-models_detail = 전체 턴의 { $percent }%를 { $agent }에서 실행
wrapped-busiest_day_lead = 가장 바빴던 날
wrapped-busiest_day_detail =
    { $turns ->
       *[other] { $turns_text }턴
    }, 에이전트 작업 { $duration }
wrapped-time_of_day_lead = 가장 바쁜 한 시간의 시작
wrapped-time_of_day_detail = 전체 턴의 { $percent }%가 이 시간에 시작
wrapped-longest_lead = 가장 길었던 턴
wrapped-longest_detail = { $day }, { $model }
wrapped-streak_lead = 가장 긴 연속 기록
wrapped-streak_unit =
    { $days ->
       *[other] 일
    }
wrapped-streak_detail = { $from }부터 { $to }까지 매일 에이전트가 작업
wrapped-pull_requests_lead = 에이전트가 연 개수
wrapped-pull_requests_unit =
    { $count ->
       *[other] 풀 리퀘스트
    }
wrapped-pull_requests_detail = 지금까지 { $merged }개 병합
wrapped-interns_lead = Intern이 실행한 횟수
wrapped-interns_detail = 전체 턴의 { $percent }%, 작업 { $duration }
wrapped-hours_minutes = { $hours }시간 { $minutes }분
wrapped-hours = { $hours }시간
wrapped-minutes = { $minutes }분
wrapped-note_start = 기록이 있는 첫날인 { $day }부터 집계했습니다.
wrapped-note_missing =
    { $count ->
       *[other] { $names }을(를) 집계할 수 없어 해당 채팅이 빠졌습니다.
    }
wrapped-note_cloud = 클라우드 컴퓨터의 채팅은 집계하지 않습니다.
wrapped-share_name = Zuse Wrapped { $year }
wrapped-share_hours =
    { $hours ->
       *[other] 시간의 에이전트 작업
    }
wrapped-share_turns =
    { $turns ->
       *[other] 턴
    }
wrapped-share_streak = 가장 긴 연속 기록
wrapped-share_days =
    { $days ->
       *[other] { $days_text }일
    }
wrapped-share_pull_requests =
    { $count ->
       *[other] 풀 리퀘스트
    }
wrapped-share_model = 가장 많이 사용한 모델
wrapped-open = Wrapped { $year } 열기
wrapped-entry_title = Wrapped { $year }
wrapped-entry_detail = 에이전트와 함께한 한 해 보기
wrapped-share_title = 한 해 공유하기
wrapped-share_detail = 이미지에는 프로젝트 이름, 컴퓨터 이름, 비용이 없습니다.
wrapped-save_image = 이미지 저장
wrapped-copy_image = 이미지 복사
wrapped-copied = 복사됨
wrapped-saved = 저장됨
wrapped-save_failed = 이미지를 저장할 수 없습니다.
wrapped-next = 다음
wrapped-back = 뒤로
wrapped-close = 닫기
wrapped-loading = 한 해를 집계하는 중…
wrapped-private = 사용자의 컴퓨터에서 집계합니다. 아무것도 업로드하지 않습니다.
wrapped-empty_title = 아직 보여 줄 내용이 부족합니다
wrapped-empty_detail = Wrapped를 보려면 { $year }년에 { $turns }턴 이상이 필요합니다. 채팅을 조금 더 한 뒤 다시 확인하세요.
wrapped-failed_title = 한 해를 집계할 수 없습니다
wrapped-retry = 다시 시도
wrapped-hide = 내년까지 숨기기
