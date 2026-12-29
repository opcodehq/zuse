wrapped-title = Wrapped { $year }
wrapped-opening_lead = 你與代理程式的一年
wrapped-turns_lead = 你的代理程式完成了
wrapped-turns_unit =
    { $turns ->
       *[other] 輪
    }
wrapped-turns_detail =
    { $chats ->
       *[other] 來自 { $chats_text } 個聊天
    }，{ $days ->
       *[other] 分布在 { $days_text } 天
    }
wrapped-time_of_day_lead = 你最忙的一小時始於
wrapped-pull_requests_lead = 你的代理程式開啟了
wrapped-pull_requests_unit =
    { $count ->
       *[other] 個提取要求
    }
wrapped-pull_requests_detail = 目前已合併 { $merged } 個
wrapped-interns_lead = 你的 Intern 完成了
wrapped-interns_detail = 占全部輪次的 { $percent }%，工作 { $duration }
wrapped-pass_title = 老闆識別證
wrapped-pass_holder = 代理程式都向你回報
wrapped-review_title = 績效考核
wrapped-review_subject = 你的代理程式，{ $year }
wrapped-review_turns = 完成輪次
wrapped-review_chats = 聊天
wrapped-days_worked = 工作天數
wrapped-hours_worked = 工作時數
wrapped-review_exceeds = 超出預期
wrapped-review_day_off = 申請過休假
wrapped-tokens_lead = 你的代理程式處理了
wrapped-tokens_unit = Token
wrapped-novels_lead = 它們寫了
wrapped-novels_unit =
    { $novels ->
       *[other] Token，約合 { $novels_text } 部小說
    }
wrapped-novels_key =
    { $count ->
       *[other] 一本書代表 { $count_text } 部小說
    }
wrapped-expenses_title = 報帳單
wrapped-expenses_subject = 以 API 價格計算的 Token
wrapped-expenses_rest = 其他
wrapped-expenses_detail = 你的方案花費可能少得多。
wrapped-expenses_unpriced = 價格未知的模型未計入。
wrapped-dollars = ${ $amount }
wrapped-time_card = 打卡單
wrapped-share_of_turns = 占全部輪次的 { $percent }%
wrapped-models_title = 年度模型
wrapped-attendance_title = 出勤表
wrapped-attendance_unit =
    { $days ->
       *[other] 天有代理程式在工作
    }
wrapped-attendance_streak = 最長連續紀錄：{ $days }
wrapped-attendance_busiest = 最忙的一天：{ $day }
wrapped-pull_requests_stamp = 已合併
wrapped-certificate_lead = 代理程式風格證書
wrapped-receipt_turns = 輪次
wrapped-receipt_pull_requests = 提取要求
wrapped-receipt_longest_turn = 最長的一輪
wrapped-style_night = 夜貓子
wrapped-style_night_reason = { $percent }% 的輪次在晚上 10 點到凌晨 5 點之間開始。
wrapped-style_weekend = 週末建造者
wrapped-style_weekend_reason = { $percent }% 的輪次在週末執行。
wrapped-style_early = 早起的鳥兒
wrapped-style_early_reason = { $percent }% 的輪次在早上 5 點到 9 點之間開始。
wrapped-style_delegator = 放手高手
wrapped-style_delegator_reason = 你的 Intern 完成了全部輪次的 { $percent }%。
wrapped-style_explorer = 模型探險家
wrapped-style_explorer_reason = 你用過 { $count } 個模型，從未只選一個。
wrapped-style_streak = 堅持達人
wrapped-style_streak_reason = 代理程式連續 { $days } 天為你工作。
wrapped-style_marathon = 馬拉松選手
wrapped-style_marathon_reason = 有一輪執行了 { $duration }，你讓它跑到了終點。
wrapped-style_shipper = 交付機器
wrapped-style_shipper_reason = 你的代理程式開啟了 { $count } 個提取要求。
wrapped-style_loyal = 專一派
wrapped-style_loyal_reason = { $model } 完成了全部輪次的 { $percent }%。
wrapped-style_all_rounder = 全能選手
wrapped-style_all_rounder_reason = 一整年，樣樣都來一點。
wrapped-hours_minutes = { $hours } 小時 { $minutes } 分
wrapped-hours = { $hours } 小時
wrapped-minutes = { $minutes } 分鐘
wrapped-note_start = 從{ $day }開始統計，這是有紀錄的第一天。
wrapped-note_missing =
    { $count ->
       *[other] 無法統計 { $names }，因此缺少其中的聊天。
    }
wrapped-note_cloud = 雲端電腦上的聊天不計入。
wrapped-note_time = 同時執行的輪次會累加。等待你的時間不計入。
wrapped-note_tokens = 一部小說以 9 萬詞計算。費用依各 API 的價格估算。
wrapped-share_name = Zuse Wrapped { $year }
wrapped-share_hours =
    { $hours ->
       *[other] 小時代理程式工作
    }
wrapped-share_streak = 最長連續紀錄
wrapped-share_days =
    { $days ->
       *[other] { $days_text } 天
    }
wrapped-share_model = 最常用的模型
wrapped-share_style = 代理程式風格
wrapped-post = 我與代理程式的 { $year } 年，由 Zuse 總結：{ $url }
wrapped-open = 開啟 Wrapped { $year }
wrapped-entry_title = Wrapped { $year }
wrapped-entry_detail = 看看你與代理程式的一年
wrapped-share_detail = 卡片不顯示專案名稱或電腦名稱。只有報帳單顯示費用。
wrapped-post_on_x = 發布到 X
wrapped-post_ready = 圖片已複製，請貼到你的貼文中。
wrapped-save_image = 儲存圖片
wrapped-copy_image = 複製圖片
wrapped-copied = 已複製
wrapped-saved = 已儲存
wrapped-save_failed = 無法儲存圖片。
wrapped-next = 下一張
wrapped-back = 上一張
wrapped-close = 關閉
wrapped-loading = 正在統計你的一年…
wrapped-private = 在你自己的電腦上統計，不會上傳任何內容。
wrapped-how = 統計方式
wrapped-empty_title = 內容還不夠多
wrapped-empty_detail = Wrapped 需要 { $year } 年至少有 { $turns } 輪。再進行幾次聊天後回來看看。
wrapped-failed_title = 無法統計你的一年
wrapped-retry = 重試
wrapped-hide = 隱藏到明年
