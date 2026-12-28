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
wrapped-turns_key =
    { $count ->
        [one] Each square is one turn
       *[other] Each square is { $count_text } turns
    }

wrapped-time_lead = They worked for
wrapped-time_unit =
    { $hours ->
        [one] hour
       *[other] hours
    }
wrapped-time_days = That is more than { $days } days without a break

wrapped-models_lead = The model you used most
wrapped-models_detail = { $agent } took { $percent }% of all turns

wrapped-busiest_day_lead = Your busiest day
wrapped-busiest_day_detail =
    { $turns ->
        [one] 1 turn
       *[other] { $turns_text } turns
    } and { $duration } of agent work

# The figure is an hour of the day, such as 2 PM.
wrapped-time_of_day_lead = Your busiest hour starts at
wrapped-time_of_day_detail = { $percent }% of all turns started in that hour

wrapped-longest_lead = The longest turn ran for
wrapped-longest_detail = { $day }, with { $model }

wrapped-streak_lead = Your longest streak
wrapped-streak_unit =
    { $days ->
        [one] day
       *[other] days
    }
wrapped-streak_detail = An agent worked every day from { $from } to { $to }

wrapped-pull_requests_lead = Your agents opened
wrapped-pull_requests_unit =
    { $count ->
        [one] pull request
       *[other] pull requests
    }
wrapped-pull_requests_detail = { $merged } merged so far

wrapped-interns_lead = Your Interns took
wrapped-interns_detail = { $percent }% of all turns, { $duration } of work

# Short durations: hours and minutes, hours alone, minutes alone.
wrapped-style_lead = Your agent style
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
wrapped-share_detail = No card shows project names, computer names or costs.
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
