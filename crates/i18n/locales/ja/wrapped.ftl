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
wrapped-time_of_day_lead = いちばん忙しい 1 時間の始まり
wrapped-pull_requests_lead = エージェントが開いた数
wrapped-pull_requests_unit =
    { $count ->
       *[other] 件のプルリクエスト
    }
wrapped-pull_requests_detail = これまでに { $merged } 件をマージ
wrapped-interns_lead = Intern が動いた回数
wrapped-interns_detail = 全ターンの { $percent }%、作業 { $duration }
wrapped-pass_title = ボス証
wrapped-pass_holder = エージェントの上司はあなた
wrapped-review_title = 人事評価
wrapped-review_subject = エージェント { $year }
wrapped-review_turns = ターン数
wrapped-review_chats = チャット
wrapped-days_worked = 稼働日数
wrapped-hours_worked = 稼働時間
wrapped-review_exceeds = 期待を上回る
wrapped-review_day_off = 休みを希望した
wrapped-tokens_lead = エージェントが処理した量
wrapped-tokens_unit = トークン
wrapped-novels_lead = 書いた量
wrapped-novels_unit =
    { $novels ->
       *[other] トークン、小説およそ { $novels_text } 冊分
    }
wrapped-novels_key =
    { $count ->
       *[other] 本 1 冊は小説 { $count_text } 冊分
    }
wrapped-expenses_title = 経費精算書
wrapped-expenses_subject = トークンを API 料金で換算
wrapped-expenses_rest = その他
wrapped-expenses_detail = 実際のプラン料金はずっと安いかもしれません。
wrapped-expenses_unpriced = 料金が不明なモデルは含みません。
wrapped-dollars = ${ $amount }
wrapped-time_card = タイムカード
wrapped-share_of_turns = 全ターンの { $percent }%
wrapped-models_title = 今年のモデル
wrapped-attendance_title = 出勤簿
wrapped-attendance_unit =
    { $days ->
       *[other] 日、エージェントが稼働
    }
wrapped-attendance_streak = 最長の連続記録：{ $days }
wrapped-attendance_busiest = いちばん忙しかった日：{ $day }
wrapped-pull_requests_stamp = マージ済み
wrapped-certificate_lead = エージェントスタイル認定証
wrapped-receipt_turns = ターン
wrapped-receipt_pull_requests = プルリクエスト
wrapped-receipt_longest_turn = 最長のターン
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
wrapped-note_tokens = 小説 1 冊は 9 万語として計算しています。費用は各 API の料金による概算です。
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
wrapped-share_detail = カードにプロジェクト名やコンピューター名は表示されません。費用が載るのは経費精算書だけです。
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
