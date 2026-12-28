wrapped-title = Wrapped { $year }
wrapped-opening_lead = 你與代理程式的一年
wrapped-opening_detail = { $from }至{ $to }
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
wrapped-time_lead = 它們工作了
wrapped-time_unit =
    { $hours ->
       *[other] 小時
    }
wrapped-time_detail = 同時執行的輪次會累加。等待你的時間不計入。
wrapped-models_lead = 你最常用的模型
wrapped-models_detail = { $agent } 完成了全部輪次的 { $percent }%
wrapped-busiest_day_lead = 你最忙的一天
wrapped-busiest_day_detail =
    { $turns ->
       *[other] { $turns_text } 輪
    }，代理程式工作 { $duration }
wrapped-time_of_day_lead = 你最忙的一小時始於
wrapped-time_of_day_detail = { $percent }% 的輪次在這一小時內開始
wrapped-longest_lead = 最長的一輪執行了
wrapped-longest_detail = { $day }，使用 { $model }
wrapped-streak_lead = 你最長的連續紀錄
wrapped-streak_unit =
    { $days ->
       *[other] 天
    }
wrapped-streak_detail = { $from }至{ $to }，每天都有代理程式在工作
wrapped-pull_requests_lead = 你的代理程式開啟了
wrapped-pull_requests_unit =
    { $count ->
       *[other] 個提取要求
    }
wrapped-pull_requests_detail = 目前已合併 { $merged } 個
wrapped-interns_lead = 你的 Intern 完成了
wrapped-interns_detail = 占全部輪次的 { $percent }%，工作 { $duration }
wrapped-hours_minutes = { $hours } 小時 { $minutes } 分
wrapped-hours = { $hours } 小時
wrapped-minutes = { $minutes } 分鐘
wrapped-note_start = 從{ $day }開始統計，這是有紀錄的第一天。
wrapped-note_missing =
    { $count ->
       *[other] 無法統計 { $names }，因此缺少其中的聊天。
    }
wrapped-note_cloud = 雲端電腦上的聊天不計入。
wrapped-share_name = Zuse Wrapped { $year }
wrapped-share_hours =
    { $hours ->
       *[other] 小時代理程式工作
    }
wrapped-share_turns =
    { $turns ->
       *[other] 輪
    }
wrapped-share_streak = 最長連續紀錄
wrapped-share_days =
    { $days ->
       *[other] { $days_text } 天
    }
wrapped-share_pull_requests =
    { $count ->
       *[other] 個提取要求
    }
wrapped-share_model = 最常用的模型
wrapped-open = 開啟 Wrapped { $year }
wrapped-entry_title = Wrapped { $year }
wrapped-entry_detail = 看看你與代理程式的一年
wrapped-share_title = 分享你的一年
wrapped-share_detail = 圖片不含專案名稱、電腦名稱或費用。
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
wrapped-empty_title = 內容還不夠多
wrapped-empty_detail = Wrapped 需要 { $year } 年至少有 { $turns } 輪。再進行幾次聊天後回來看看。
wrapped-failed_title = 無法統計你的一年
wrapped-retry = 重試
wrapped-hide = 隱藏到明年
