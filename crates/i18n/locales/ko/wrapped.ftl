wrapped-title = Wrapped { $year }
wrapped-opening_lead = 에이전트와 함께한 한 해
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
wrapped-turns_key =
    { $count ->
       *[other] 사각형 하나가 { $count_text }턴
    }
wrapped-time_lead = 에이전트가 일한 시간
wrapped-time_unit =
    { $hours ->
       *[other] 시간
    }
wrapped-time_days = 쉬지 않고 { $days }일이 넘는 시간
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
wrapped-style_lead = 나의 에이전트 스타일
wrapped-style_night = 올빼미형
wrapped-style_night_reason = 전체 턴의 { $percent }%가 밤 10시에서 새벽 5시 사이에 시작
wrapped-style_weekend = 주말 개발자
wrapped-style_weekend_reason = 전체 턴의 { $percent }%가 주말에 실행
wrapped-style_early = 아침형
wrapped-style_early_reason = 전체 턴의 { $percent }%가 오전 5시에서 9시 사이에 시작
wrapped-style_delegator = 위임의 달인
wrapped-style_delegator_reason = 전체 턴의 { $percent }%를 Intern이 실행
wrapped-style_explorer = 모델 탐험가
wrapped-style_explorer_reason = 모델 { $count }개를 쓰며 하나에 정착하지 않았어요
wrapped-style_streak = 꾸준함의 달인
wrapped-style_streak_reason = { $days }일 연속으로 에이전트가 작업
wrapped-style_marathon = 마라톤 러너
wrapped-style_marathon_reason = { $duration } 동안 이어진 턴을 끝까지 기다렸어요
wrapped-style_shipper = 출시 머신
wrapped-style_shipper_reason = 에이전트가 풀 리퀘스트 { $count }개를 생성
wrapped-style_loyal = 한 모델만 고집
wrapped-style_loyal_reason = 전체 턴의 { $percent }%를 { $model }에서 실행
wrapped-style_all_rounder = 만능형
wrapped-style_all_rounder_reason = 일 년 내내 이것저것 골고루
wrapped-hours_minutes = { $hours }시간 { $minutes }분
wrapped-hours = { $hours }시간
wrapped-minutes = { $minutes }분
wrapped-note_start = 기록이 있는 첫날인 { $day }부터 집계했습니다.
wrapped-note_missing =
    { $count ->
       *[other] { $names }을(를) 집계할 수 없어 해당 채팅이 빠졌습니다.
    }
wrapped-note_cloud = 클라우드 컴퓨터의 채팅은 집계하지 않습니다.
wrapped-note_time = 동시에 실행된 턴은 합산합니다. 사용자를 기다린 시간은 제외합니다.
wrapped-share_name = Zuse Wrapped { $year }
wrapped-share_hours =
    { $hours ->
       *[other] 시간의 에이전트 작업
    }
wrapped-share_streak = 가장 긴 연속 기록
wrapped-share_days =
    { $days ->
       *[other] { $days_text }일
    }
wrapped-share_model = 가장 많이 사용한 모델
wrapped-share_style = 에이전트 스타일
wrapped-post = 에이전트와 함께한 { $year }년, Zuse로 정리했어요: { $url }
wrapped-open = Wrapped { $year } 열기
wrapped-entry_title = Wrapped { $year }
wrapped-entry_detail = 에이전트와 함께한 한 해 보기
wrapped-share_detail = 카드에는 프로젝트 이름, 컴퓨터 이름, 비용이 나오지 않습니다.
wrapped-post_on_x = X에 게시
wrapped-post_ready = 이미지를 복사했습니다. 게시물에 붙여 넣으세요.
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
wrapped-how = 집계 방식
wrapped-empty_title = 아직 보여 줄 내용이 부족합니다
wrapped-empty_detail = Wrapped를 보려면 { $year }년에 { $turns }턴 이상이 필요합니다. 채팅을 조금 더 한 뒤 다시 확인하세요.
wrapped-failed_title = 한 해를 집계할 수 없습니다
wrapped-retry = 다시 시도
wrapped-hide = 내년까지 숨기기
