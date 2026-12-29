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
wrapped-time_of_day_lead = 你最忙的一小时始于
wrapped-pull_requests_lead = 你的智能体打开了
wrapped-pull_requests_unit =
    { $count ->
       *[other] 个拉取请求
    }
wrapped-pull_requests_detail = 目前已合并 { $merged } 个
wrapped-interns_lead = 你的 Intern 完成了
wrapped-interns_detail = 占全部轮次的 { $percent }%，工作 { $duration }
wrapped-pass_title = 老板工牌
wrapped-pass_holder = 智能体都向你汇报
wrapped-review_title = 绩效考核
wrapped-review_subject = 你的智能体，{ $year }
wrapped-review_turns = 完成轮次
wrapped-review_chats = 聊天
wrapped-days_worked = 工作天数
wrapped-hours_worked = 工作时数
wrapped-review_exceeds = 超出预期
wrapped-review_day_off = 申请过休假
wrapped-tokens_lead = 你的智能体处理了
wrapped-tokens_unit = Token
wrapped-novels_lead = 它们写了
wrapped-novels_unit =
    { $novels ->
       *[other] Token，约合 { $novels_text } 部小说
    }
wrapped-novels_key =
    { $count ->
       *[other] 一本书代表 { $count_text } 部小说
    }
wrapped-expenses_title = 报销单
wrapped-expenses_subject = 按 API 价格计算的 Token
wrapped-expenses_rest = 其他
wrapped-expenses_detail = 你的套餐花费可能要少得多。
wrapped-expenses_unpriced = 价格未知的模型未计入。
wrapped-dollars = ${ $amount }
wrapped-time_card = 考勤卡
wrapped-share_of_turns = 占全部轮次的 { $percent }%
wrapped-models_title = 年度模型
wrapped-attendance_title = 出勤表
wrapped-attendance_unit =
    { $days ->
       *[other] 天有智能体在工作
    }
wrapped-attendance_streak = 最长连续记录：{ $days }
wrapped-attendance_busiest = 最忙的一天：{ $day }
wrapped-pull_requests_stamp = 已合并
wrapped-certificate_lead = 智能体风格证书
wrapped-receipt_turns = 轮次
wrapped-receipt_pull_requests = 拉取请求
wrapped-receipt_longest_turn = 最长的一轮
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
wrapped-note_tokens = 一部小说按 9 万词计算。费用按各 API 的价格估算。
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
wrapped-share_detail = 卡片不显示项目名称或计算机名称。只有报销单显示费用。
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
