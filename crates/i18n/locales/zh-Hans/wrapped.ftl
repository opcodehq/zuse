wrapped-title = Wrapped { $year }
wrapped-opening_lead = 你与智能体的一年
wrapped-turns_lead = 你的智能体完成了
wrapped-turns_unit =
    { $turns ->
       *[other] 轮
    }
wrapped-turns_detail =
    { $chats ->
       *[other] 来自 { $chats_text } 个对话
    }，{ $days ->
       *[other] 分布在 { $days_text } 天
    }
wrapped-turns_key =
    { $count ->
       *[other] 每个方块代表 { $count_text } 轮
    }
wrapped-time_lead = 它们工作了
wrapped-time_unit =
    { $hours ->
       *[other] 小时
    }
wrapped-time_days = 相当于连续工作超过 { $days } 天
wrapped-models_lead = 你最常用的模型
wrapped-models_detail = { $agent } 完成了全部轮次的 { $percent }%
wrapped-busiest_day_lead = 你最忙的一天
wrapped-busiest_day_detail =
    { $turns ->
       *[other] { $turns_text } 轮
    }，智能体工作 { $duration }
wrapped-time_of_day_lead = 你最忙的一小时始于
wrapped-time_of_day_detail = { $percent }% 的轮次在这一小时内开始
wrapped-longest_lead = 最长的一轮运行了
wrapped-longest_detail = { $day }，使用 { $model }
wrapped-streak_lead = 你最长的连续记录
wrapped-streak_unit =
    { $days ->
       *[other] 天
    }
wrapped-streak_detail = { $from }至{ $to }，每天都有智能体在工作
wrapped-pull_requests_lead = 你的智能体打开了
wrapped-pull_requests_unit =
    { $count ->
       *[other] 个拉取请求
    }
wrapped-pull_requests_detail = 目前已合并 { $merged } 个
wrapped-interns_lead = 你的 Intern 完成了
wrapped-interns_detail = 占全部轮次的 { $percent }%，工作 { $duration }
wrapped-style_lead = 你的智能体风格
wrapped-style_night = 夜猫子
wrapped-style_night_reason = { $percent }% 的轮次在晚上 10 点到凌晨 5 点之间开始。
wrapped-style_weekend = 周末建造者
wrapped-style_weekend_reason = { $percent }% 的轮次在周末运行。
wrapped-style_early = 早起的鸟儿
wrapped-style_early_reason = { $percent }% 的轮次在早上 5 点到 9 点之间开始。
wrapped-style_delegator = 放手高手
wrapped-style_delegator_reason = 你的 Intern 完成了全部轮次的 { $percent }%。
wrapped-style_explorer = 模型探险家
wrapped-style_explorer_reason = 你用过 { $count } 个模型，从未只选一个。
wrapped-style_streak = 坚持达人
wrapped-style_streak_reason = 智能体连续 { $days } 天为你工作。
wrapped-style_marathon = 马拉松选手
wrapped-style_marathon_reason = 有一轮运行了 { $duration }，你让它跑到了终点。
wrapped-style_shipper = 交付机器
wrapped-style_shipper_reason = 你的智能体打开了 { $count } 个拉取请求。
wrapped-style_loyal = 专一派
wrapped-style_loyal_reason = { $model } 完成了全部轮次的 { $percent }%。
wrapped-style_all_rounder = 全能选手
wrapped-style_all_rounder_reason = 一整年，样样都来一点。
wrapped-hours_minutes = { $hours } 小时 { $minutes } 分
wrapped-hours = { $hours } 小时
wrapped-minutes = { $minutes } 分钟
wrapped-note_start = 从{ $day }开始统计，这是有记录的第一天。
wrapped-note_missing =
    { $count ->
       *[other] 无法统计 { $names }，因此缺少其中的对话。
    }
wrapped-note_cloud = 云端计算机上的对话不计入。
wrapped-note_time = 同时运行的轮次会累加。等待你的时间不计入。
wrapped-share_name = Zuse Wrapped { $year }
wrapped-share_hours =
    { $hours ->
       *[other] 小时智能体工作
    }
wrapped-share_streak = 最长连续记录
wrapped-share_days =
    { $days ->
       *[other] { $days_text } 天
    }
wrapped-share_model = 最常用的模型
wrapped-share_style = 智能体风格
wrapped-post = 我与智能体的 { $year } 年，由 Zuse 总结：{ $url }
wrapped-open = 打开 Wrapped { $year }
wrapped-entry_title = Wrapped { $year }
wrapped-entry_detail = 看看你与智能体的一年
wrapped-share_detail = 卡片不显示项目名称、计算机名称或费用。
wrapped-post_on_x = 发布到 X
wrapped-post_ready = 图片已复制，请粘贴到你的帖子中。
wrapped-save_image = 保存图片
wrapped-copy_image = 复制图片
wrapped-copied = 已复制
wrapped-saved = 已保存
wrapped-save_failed = 无法保存图片。
wrapped-next = 下一张
wrapped-back = 上一张
wrapped-close = 关闭
wrapped-loading = 正在统计你的一年…
wrapped-private = 在你自己的计算机上统计，不会上传任何内容。
wrapped-how = 统计方式
wrapped-empty_title = 内容还不够多
wrapped-empty_detail = Wrapped 需要 { $year } 年至少有 { $turns } 轮。再进行几次对话后回来看看。
wrapped-failed_title = 无法统计你的一年
wrapped-retry = 重试
wrapped-hide = 隐藏到明年
