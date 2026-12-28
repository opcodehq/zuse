wrapped-title = Wrapped { $year }
wrapped-opening_lead = エージェントと過ごした一年
wrapped-turns_lead = エージェントが動いた回数
wrapped-turns_unit =
    { $turns ->
       *[other] ターン
    }
wrapped-turns_detail =
    { $chats ->
       *[other] { $chats_text } 件のチャット
    }、{ $days ->
       *[other] { $days_text } 日間
    }
wrapped-turns_key =
    { $count ->
       *[other] 四角 1 つが { $count_text } ターン
    }
wrapped-time_lead = エージェントが働いた時間
wrapped-time_unit =
    { $hours ->
       *[other] 時間
    }
wrapped-time_days = 休みなしで { $days } 日を超える長さ
wrapped-models_lead = いちばん使ったモデル
wrapped-models_detail = 全ターンの { $percent }% を { $agent } が担当
wrapped-busiest_day_lead = いちばん忙しかった日
wrapped-busiest_day_detail =
    { $turns ->
       *[other] { $turns_text } ターン
    }、エージェントの作業 { $duration }
wrapped-time_of_day_lead = いちばん忙しい 1 時間の始まり
wrapped-time_of_day_detail = 全ターンの { $percent }% がこの 1 時間に開始
wrapped-longest_lead = いちばん長かったターン
wrapped-longest_detail = { $day }、{ $model }
wrapped-streak_lead = 最長の連続記録
wrapped-streak_unit =
    { $days ->
       *[other] 日
    }
wrapped-streak_detail = { $from }から{ $to }まで毎日エージェントが稼働
wrapped-pull_requests_lead = エージェントが開いた数
wrapped-pull_requests_unit =
    { $count ->
       *[other] 件のプルリクエスト
    }
wrapped-pull_requests_detail = これまでに { $merged } 件をマージ
wrapped-interns_lead = Intern が動いた回数
wrapped-interns_detail = 全ターンの { $percent }%、作業 { $duration }
wrapped-style_lead = あなたのエージェントスタイル
wrapped-style_night = 夜型
wrapped-style_night_reason = 全ターンの { $percent }% が 22 時から 5 時の間に開始。
wrapped-style_weekend = 週末ビルダー
wrapped-style_weekend_reason = 全ターンの { $percent }% が週末に稼働。
wrapped-style_early = 早起き
wrapped-style_early_reason = 全ターンの { $percent }% が 5 時から 9 時の間に開始。
wrapped-style_delegator = 任せ上手
wrapped-style_delegator_reason = 全ターンの { $percent }% を Intern が担当。
wrapped-style_explorer = モデル探検家
wrapped-style_explorer_reason = { $count } 種類のモデルを使い、ひとつに絞りませんでした。
wrapped-style_streak = 継続の達人
wrapped-style_streak_reason = { $days } 日連続でエージェントが稼働。
wrapped-style_marathon = マラソンランナー
wrapped-style_marathon_reason = { $duration } のターンを最後まで見届けました。
wrapped-style_shipper = リリースマシン
wrapped-style_shipper_reason = エージェントが { $count } 件のプルリクエストを作成。
wrapped-style_loyal = 一途なモデル派
wrapped-style_loyal_reason = 全ターンの { $percent }% を { $model } が担当。
wrapped-style_all_rounder = オールラウンダー
wrapped-style_all_rounder_reason = 一年を通して、なんでも少しずつ。
wrapped-hours_minutes = { $hours } 時間 { $minutes } 分
wrapped-hours = { $hours } 時間
wrapped-minutes = { $minutes } 分
wrapped-note_start = 記録がある最初の日、{ $day }から数えています。
wrapped-note_missing =
    { $count ->
       *[other] { $names } を集計できなかったため、そのチャットは含まれていません。
    }
wrapped-note_cloud = クラウドコンピューターのチャットは含みません。
wrapped-note_time = 同時に動いたターンは合計しています。あなたを待っていた時間は含みません。
wrapped-share_name = Zuse Wrapped { $year }
wrapped-share_hours =
    { $hours ->
       *[other] 時間のエージェント作業
    }
wrapped-share_streak = 最長の連続記録
wrapped-share_days =
    { $days ->
       *[other] { $days_text } 日
    }
wrapped-share_model = いちばん使ったモデル
wrapped-share_style = エージェントスタイル
wrapped-post = エージェントと過ごした { $year } 年を Zuse でまとめました: { $url }
wrapped-open = Wrapped { $year } を開く
wrapped-entry_title = Wrapped { $year }
wrapped-entry_detail = エージェントとの一年を見る
wrapped-share_detail = カードにプロジェクト名、コンピューター名、費用は表示されません。
wrapped-post_on_x = X に投稿
wrapped-post_ready = 画像をコピーしました。投稿に貼り付けてください。
wrapped-save_image = 画像を保存
wrapped-copy_image = 画像をコピー
wrapped-copied = コピーしました
wrapped-saved = 保存しました
wrapped-save_failed = 画像を保存できませんでした。
wrapped-next = 次へ
wrapped-back = 戻る
wrapped-close = 閉じる
wrapped-loading = 一年を集計しています…
wrapped-private = お使いのコンピューターで集計しています。何もアップロードされません。
wrapped-how = 集計方法
wrapped-empty_title = まだ十分な記録がありません
wrapped-empty_detail = Wrapped には { $year } 年に { $turns } ターン以上が必要です。もう少しチャットしてからお試しください。
wrapped-failed_title = 一年を集計できませんでした
wrapped-retry = 再試行
wrapped-hide = 来年まで非表示
