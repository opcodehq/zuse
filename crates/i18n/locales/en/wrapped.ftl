# Wrapped: a story about the user's year with agents, one idea per card.
# On a card the lead stands above a large figure with its unit, and the detail
# below it. Lead, figure and unit read on from each other where that is natural.
# Numbers, dates, durations and model names arrive formatted.

wrapped-title = Wrapped { $year }

wrapped-opening_lead = Your year with agents

# { $turns } decides the plural; the figure above shows the number.
wrapped-turns_lead = Your agents took
wrapped-turns_unit =
    { $turns ->
        [one] turn
       *[other] turns
    }
wrapped-turns_detail =
    { $chats ->
        [one] in 1 chat
       *[other] in { $chats_text } chats
    }, on { $days ->
        [one] 1 day
       *[other] { $days_text } days
    }

# The figure is an hour of the day, such as 2 PM.
wrapped-time_of_day_lead = Your busiest hour starts at

wrapped-pull_requests_lead = Your agents opened
wrapped-pull_requests_unit =
    { $count ->
        [one] pull request
       *[other] pull requests
    }
wrapped-pull_requests_detail = { $merged } merged so far

wrapped-interns_lead = Your Interns took
wrapped-interns_detail = { $percent }% of all turns, { $duration } of work

# The reader's own staff pass: agents are their interns.
wrapped-pass_title = Boss pass
wrapped-pass_holder = The one the agents report to

# A form about the agents, with two boxes: the first is ticked, the second is not.
wrapped-review_title = Performance review
wrapped-review_subject = Your agents, { $year }
wrapped-review_turns = Turns taken
wrapped-review_chats = Chats
wrapped-days_worked = Days worked
wrapped-hours_worked = Hours worked
wrapped-review_exceeds = Exceeds expectations
wrapped-review_day_off = Asked for a day off

# { $novels } and { $count } decide the plural.
wrapped-tokens_lead = Your agents got through
wrapped-tokens_unit = tokens
wrapped-novels_lead = They wrote
wrapped-novels_unit =
    { $novels ->
        [one] tokens, about 1 novel
       *[other] tokens, about { $novels_text } novels
    }
wrapped-novels_key =
    { $count ->
        [one] One book is one novel
       *[other] One book is { $count_text } novels
    }

# { $amount } is a whole number of US dollars.
wrapped-expenses_title = Expense report
wrapped-expenses_subject = Your tokens at API prices
wrapped-expenses_rest = Everything else
wrapped-expenses_detail = Your plans may have cost you far less.
wrapped-expenses_unpriced = Models without a known price are left out.
wrapped-dollars = ${ $amount }

# Labels on other forms, a stamp and a receipt.
wrapped-time_card = Time card
wrapped-share_of_turns = { $percent }% of turns
wrapped-models_title = Model of the year
wrapped-attendance_title = Attendance
wrapped-attendance_unit =
    { $days ->
        [one] day with an agent at work
       *[other] days with an agent at work
    }
wrapped-attendance_streak = Longest streak: { $days }
wrapped-attendance_busiest = Busiest: { $day }
wrapped-pull_requests_stamp = Merged
wrapped-certificate_lead = This certifies your agent style
wrapped-receipt_turns = Turns
wrapped-receipt_pull_requests = Pull requests
wrapped-receipt_longest_turn = Longest turn

# Short durations: hours and minutes, hours alone, minutes alone.
wrapped-style_night = Night owl
wrapped-style_night_reason = { $percent }% of all turns started between 10 PM and 5 AM.
wrapped-style_weekend = Weekend builder
wrapped-style_weekend_reason = { $percent }% of all turns ran on a weekend.
wrapped-style_early = Early bird
wrapped-style_early_reason = { $percent }% of all turns started between 5 and 9 AM.
wrapped-style_delegator = Great delegator
wrapped-style_delegator_reason = Your Interns took { $percent }% of all turns.
wrapped-style_explorer = Model explorer
wrapped-style_explorer_reason = You worked with { $count } models and never settled on one.
wrapped-style_streak = Streak keeper
wrapped-style_streak_reason = An agent worked for you { $days } days in a row.
wrapped-style_marathon = Marathon runner
wrapped-style_marathon_reason = One turn ran for { $duration } and you let it finish.
wrapped-style_shipper = Shipping machine
wrapped-style_shipper_reason = Your agents opened { $count } pull requests.
wrapped-style_loyal = One-model fan
wrapped-style_loyal_reason = { $model } took { $percent }% of all turns.
wrapped-style_all_rounder = All-rounder
wrapped-style_all_rounder_reason = A bit of everything, all year long.

wrapped-hours_minutes = { $hours } h { $minutes } min
wrapped-hours = { $hours } h
wrapped-minutes = { $minutes } min

# What the numbers leave out.
wrapped-note_start = Counted from { $day }, the first day with a record.
wrapped-note_missing =
    { $count ->
        [one] { $names } could not be counted, so its chats are missing.
       *[other] { $names } could not be counted, so their chats are missing.
    }
wrapped-note_cloud = Chats on cloud computers are not counted.
wrapped-note_time = Turns that ran at the same time are added together. Time spent waiting for you is left out.
wrapped-note_tokens = A novel is taken as 90,000 words. Costs are estimates at the prices of each API.

# The picture to share. Each line stands beside or below its number.
# Heads the picture: people who see it should know which app made it.
wrapped-share_name = Zuse Wrapped { $year }
wrapped-share_hours =
    { $hours ->
        [one] hour of agent work
       *[other] hours of agent work
    }
wrapped-share_streak = longest streak
wrapped-share_days =
    { $days ->
        [one] 1 day
       *[other] { $days_text } days
    }
wrapped-share_model = most used model
wrapped-share_style = agent style
wrapped-post = My { $year } with agents, wrapped by Zuse: { $url }

# The screen around the cards.
wrapped-open = Open Wrapped { $year }
wrapped-entry_title = Wrapped { $year }
wrapped-entry_detail = See your year with agents
wrapped-share_detail = No card shows project names or computer names. Only the expense report shows costs.
wrapped-post_on_x = Post on X
wrapped-post_ready = Image copied. Paste it into your post.
wrapped-save_image = Save image
wrapped-copy_image = Copy image
wrapped-copied = Copied
wrapped-saved = Saved
wrapped-save_failed = The image could not be saved.
wrapped-next = Next
wrapped-back = Back
wrapped-close = Close
wrapped-loading = Adding up your year…
wrapped-private = Counted on your own computers. Nothing is uploaded.
wrapped-how = How it counts
wrapped-empty_title = Not enough to tell yet
wrapped-empty_detail = Wrapped needs at least { $turns } turns in { $year }. Come back after a few more chats.
wrapped-failed_title = Your year could not be counted
wrapped-retry = Try again
wrapped-hide = Hide until next year
