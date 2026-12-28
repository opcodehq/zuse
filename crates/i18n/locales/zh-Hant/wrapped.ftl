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
wrapped-turns_key =
    { $count ->
       *[other] 每個方塊代表 { $count_text } 輪
    }
wrapped-time_lead = 它們工作了
wrapped-time_unit =
    { $hours ->
       *[other] 小時
    }
wrapped-time_days = 相當於連續工作超過 { $days } 天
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
wrapped-style_lead = 你的代理程式風格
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
wrapped-share_detail = 卡片不顯示專案名稱、電腦名稱或費用。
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
