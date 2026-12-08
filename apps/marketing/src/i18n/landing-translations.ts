import type { LandingCopy } from "./landing";
import type { WebsiteLocale } from "./registry";

/**
 * The landing page's visible copy in every shipped language. Terminology
 * follows the website catalogs in src/i18n/locales so the page reads the same
 * as its metadata and FAQ. Product names stay in English.
 */
const fr: LandingCopy = {
	badge: "Zuse Cloud est en bêta",
	title: "L'espace de travail de vos agents de code.",
	subtitle:
		"Exécutez {agents} en parallèle. Développez en local ou dans le cloud, relisez chaque modification et livrez depuis n'importe où.",
	docs: "Lire la documentation",
	delegateEyebrow: "Zuse Cloud",
	delegateTitle: "Déléguez depuis n'importe où. Livrez de partout.",
	delegateBody:
		"Taguez @zuse dans Slack, Linear ou GitHub. Vos agents de code prennent le relais : ils travaillent dans le cloud et livrent des modifications prêtes à relire, même ordinateur fermé.",
	delegateCards: [
		{
			title: "Assignez depuis n'importe où",
			body: "Slack, Linear, GitHub, GitLab ou votre téléphone. Demandez là où se trouve déjà le travail.",
		},
		{
			title: "N'importe quel agent, dans le cloud",
			body: "Claude Code, Codex, Gemini ou OpenCode, chacun sur un ordinateur Linux neuf.",
		},
		{
			title: "Relisez ce qui revient",
			body: "Une pull request avec un résumé et des vérifications au vert. Fusionnez, commentez ou renvoyez-la.",
		},
	],
	platformEyebrow: "Plateforme",
	platformTitle: "Tout ce qui entoure vos agents, intégré.",
	platformBody: "Planifiez le travail, connectez les outils de votre équipe et continuez depuis le cloud ou votre téléphone.",
	platformTiles: [
		{
			title: "Automatisations",
			body: "Lancez des agents selon un planning, un webhook ou un nouveau ticket. Zuse prépare l'espace de travail, fait le travail et vous rend compte.",
		},
		{
			title: "Plugins",
			body: "Slack, Linear, GitHub, Notion, Sentry et plus encore. Les agents lisent le ticket, le fil et l'erreur avant de commencer.",
		},
		{
			title: "Zappers",
			body: "Des orchestrateurs qui découpent un objectif en fils pour vos agents et ne vous sollicitent qu'au besoin.",
		},
		{
			title: "iOS et Android",
			body: "Suivez chaque exécution depuis votre téléphone. Soyez notifié quand c'est prêt, approuvez ce qui vous attend et fusionnez de n'importe où.",
		},
	],
	workflowTitle: "Des jours de travail bouclés en un après-midi.",
	workflowBody:
		"Un prompt en entrée, une pull request relue en sortie. Zuse répartit le travail entre vos agents, isole chacun dans son propre worktree et vérifie le résultat avant qu'il ne vous parvienne.",
	quickstart: "Lire le guide de démarrage",
	tabsTitle: "Un dépôt, plusieurs agents, aucun contexte perdu.",
	tabsBody: "Découvrez ce qui fait tourner l'ensemble. Choisissez un élément pour le rejouer.",
	tabs: [
		{
			title: "Des agents en parallèle",
			body: "Chaque tâche a sa propre branche et son propre worktree Git : plusieurs agents travaillent sur un même dépôt sans se marcher dessus.",
		},
		{
			title: "Passer le relais entre agents",
			body: "Limite d'utilisation atteinte ou besoin d'un second avis ? Continuez dans un autre agent avec le plan, la transcription et les fichiers modifiés.",
		},
		{
			title: "Relire avant de livrer",
			body: "Consultez chaque fichier modifié et chaque diff, choisissez ce qui entre dans le commit, poussez et ouvrez la pull request au même endroit.",
		},
		{
			title: "En local, dans le cloud ou sur mobile",
			body: "Travaillez sur votre machine ou déplacez un fil vers un ordinateur cloud isolé, puis suivez l'avancement et recevez les notifications sur votre téléphone.",
		},
	],
	pillarsTitle: "À vous, de bout en bout.",
	pillarsBody: "Vos agents, vos abonnements, votre code. Zuse est la couche open source qui les garde organisés.",
	pillars: [
		{
			title: "Open source",
			body: "Sous licence AGPL-3.0 et développé en public. Lisez chaque ligne, hébergez-le vous-même, proposez un patch.",
		},
		{
			title: "Aucune marge sur les tokens",
			body: "Connectez-vous avec les forfaits Claude, Codex ou Gemini que vous payez déjà. Zuse ne revend jamais de tokens.",
		},
		{
			title: "Isolé par défaut",
			body: "Chaque tâche a son propre worktree en local, ou son propre ordinateur cloud tout neuf pour le dépôt que vous connectez.",
		},
		{
			title: "Partout où vous travaillez",
			body: "macOS, Windows et Linux, des chats cloud dans le navigateur, et iPhone et Android pour suivre l'avancement.",
		},
	],
	faqTitle: "Questions.",
	faqMore: ["Plus de réponses dans la ", "documentation", " ou sur ", "."],
	finalTitle: "Votre prochaine pull request commence ici.",
	finalBody: "Gratuit sur votre machine. Zuse Cloud coûte 1 $ la première semaine.",
	pricing: "Voir les tarifs",
};

const de: LandingCopy = {
	badge: "Zuse Cloud ist in der Beta",
	title: "Der Workspace für Ihre Coding-Agenten.",
	subtitle:
		"Führen Sie {agents} parallel aus. Arbeiten Sie lokal oder in der Cloud, prüfen Sie jede Änderung und liefern Sie von überall aus.",
	docs: "Zur Dokumentation",
	delegateEyebrow: "Zuse Cloud",
	delegateTitle: "Von überall delegieren. Überall ausliefern.",
	delegateBody:
		"Markieren Sie @zuse in Slack, Linear oder GitHub. Ihre Coding-Agenten übernehmen ab da: Sie arbeiten in der Cloud und liefern prüfbereite Änderungen, auch bei zugeklapptem Laptop.",
	delegateCards: [
		{
			title: "Von überall zuweisen",
			body: "Slack, Linear, GitHub, GitLab oder Ihr Telefon. Fragen Sie dort, wo die Arbeit schon liegt.",
		},
		{
			title: "Jeder Agent, in der Cloud",
			body: "Claude Code, Codex, Gemini oder OpenCode, jeweils auf einem frischen Linux-Computer.",
		},
		{
			title: "Prüfen, was zurückkommt",
			body: "Ein Pull Request mit Zusammenfassung und grünen Checks. Mergen, kommentieren oder zurückschicken.",
		},
	],
	platformEyebrow: "Plattform",
	platformTitle: "Alles rund um Ihre Agenten, schon eingebaut.",
	platformBody: "Planen Sie Arbeit ein, verbinden Sie die Tools Ihres Teams und machen Sie in der Cloud oder auf dem Telefon weiter.",
	platformTiles: [
		{
			title: "Automatisierungen",
			body: "Starten Sie Agenten nach Zeitplan, per Webhook oder bei einem neuen Issue. Zuse richtet den Workspace ein, erledigt die Arbeit und meldet sich zurück.",
		},
		{
			title: "Plugins",
			body: "Slack, Linear, GitHub, Notion, Sentry und mehr. Agenten lesen Ticket, Thread und Fehler, bevor sie loslegen.",
		},
		{
			title: "Zappers",
			body: "Orchestratoren, die ein Ziel in Threads für Ihre Agenten aufteilen und sich nur melden, wenn nötig.",
		},
		{
			title: "iOS und Android",
			body: "Verfolgen Sie jeden Lauf auf dem Telefon. Lassen Sie sich benachrichtigen, geben Sie frei, was Sie braucht, und mergen Sie von überall.",
		},
	],
	workflowTitle: "Tage an Arbeit, erledigt an einem Nachmittag.",
	workflowBody:
		"Ein Prompt rein, ein geprüfter Pull Request raus. Zuse verteilt die Arbeit auf Ihre Agenten, hält jeden in seinem eigenen Worktree und prüft das Ergebnis, bevor es bei Ihnen ankommt.",
	quickstart: "Zum Schnellstart",
	tabsTitle: "Ein Repo, viele Agenten, kein verlorener Kontext.",
	tabsBody: "Sehen Sie, was dahintersteckt. Wählen Sie einen Teil aus, um ihn erneut abzuspielen.",
	tabs: [
		{
			title: "Agenten parallel ausführen",
			body: "Jede Aufgabe bekommt ihren eigenen Branch und Git-Worktree, sodass mehrere Agenten im selben Repository arbeiten, ohne sich in die Quere zu kommen.",
		},
		{
			title: "Zwischen Agenten übergeben",
			body: "Nutzungslimit erreicht oder eine zweite Meinung gefragt? Machen Sie in einem anderen Agenten weiter – mit Plan, Verlauf und geänderten Dateien.",
		},
		{
			title: "Prüfen vor dem Ausliefern",
			body: "Sehen Sie jede geänderte Datei und jeden Diff, wählen Sie aus, was in den Commit kommt, pushen Sie und öffnen Sie den Pull Request an einem Ort.",
		},
		{
			title: "Lokal, in der Cloud oder mobil",
			body: "Arbeiten Sie auf Ihrem Rechner oder verschieben Sie einen Thread auf einen isolierten Cloud-Computer – und verfolgen Sie den Fortschritt samt Benachrichtigungen auf dem Smartphone.",
		},
	],
	pillarsTitle: "Alles in Ihrer Hand.",
	pillarsBody: "Ihre Agenten, Ihre Abonnements, Ihr Code. Zuse ist die Open-Source-Schicht, die alles geordnet hält.",
	pillars: [
		{
			title: "Open Source",
			body: "AGPL-3.0 und offen entwickelt. Lesen Sie jede Zeile, betreiben Sie es selbst, schicken Sie einen Patch.",
		},
		{
			title: "Kein Token-Aufschlag",
			body: "Melden Sie sich mit den Claude-, Codex- oder Gemini-Abos an, die Sie bereits bezahlen. Zuse verkauft keine Tokens weiter.",
		},
		{
			title: "Standardmäßig isoliert",
			body: "Jede Aufgabe bekommt lokal ihren eigenen Worktree oder einen eigenen, frischen Cloud-Computer für das verbundene Repo.",
		},
		{
			title: "Überall, wo Sie arbeiten",
			body: "macOS, Windows und Linux, Cloud-Chats im Browser sowie iPhone und Android zum Mitverfolgen.",
		},
	],
	faqTitle: "Fragen.",
	faqMore: ["Mehr in der ", "Dokumentation", " oder auf ", "."],
	finalTitle: "Ihr nächster Pull Request beginnt hier.",
	finalBody: "Kostenlos auf Ihrem Rechner. Zuse Cloud kostet in der ersten Woche 1 $.",
	pricing: "Preise ansehen",
};

const zhHans: LandingCopy = {
	badge: "Zuse Cloud 正处于 Beta 阶段",
	title: "给编程智能体用的工作区。",
	subtitle:
		"并行运行 {agents}。在本地或云端构建，审查每一处改动，随时随地发布。",
	docs: "阅读文档",
	delegateEyebrow: "Zuse Cloud",
	delegateTitle: "随处委派，处处交付。",
	delegateBody:
		"在 Slack、Linear 或 GitHub 中 @zuse。你的编程智能体会接手后续工作：在云端运行，并交付可供审查的改动，即使笔记本已经合上。",
	delegateCards: [
		{
			title: "随处分派",
			body: "Slack、Linear、GitHub、GitLab 或手机。在工作所在的地方直接提出。",
		},
		{
			title: "任意智能体，运行在云端",
			body: "Claude Code、Codex、Gemini 或 OpenCode，各自运行在全新的 Linux 电脑上。",
		},
		{
			title: "审查交回的成果",
			body: "一个附带摘要且检查全部通过的拉取请求。合并、评论，或打回重做。",
		},
	],
	platformEyebrow: "平台",
	platformTitle: "围绕智能体的一切，都已内置。",
	platformBody: "把工作排进计划，连接团队已在用的工具，在云端或手机上继续推进。",
	platformTiles: [
		{
			title: "自动化",
			body: "按计划、Webhook 或新问题触发智能体。Zuse 准备好工作区，完成工作并回报结果。",
		},
		{
			title: "插件",
			body: "Slack、Linear、GitHub、Notion、Sentry 等。智能体开工前会先读工单、对话和报错。",
		},
		{
			title: "Zappers",
			body: "把一个目标拆成多个线程交给你的智能体，只在需要你时才提醒你的编排者。",
		},
		{
			title: "iOS 与 Android",
			body: "在手机上跟进每次运行。完成时收到通知，批准需要你确认的操作，随时随地合并。",
		},
	],
	workflowTitle: "一个下午，完成几天的工作。",
	workflowBody:
		"输入一个提示，得到一个审查过的拉取请求。Zuse 把工作分配给你的智能体，让每个智能体在各自的 worktree 中工作，并在结果交到你手上之前完成检查。",
	quickstart: "阅读快速入门",
	tabsTitle: "一个仓库，多个智能体，上下文不丢失。",
	tabsBody: "看看背后是如何运作的。点选任意一项即可重新播放。",
	tabs: [
		{
			title: "并行运行智能体",
			body: "每个任务都有自己的分支和 Git worktree，多个智能体可以在同一个仓库中工作，互不干扰。",
		},
		{
			title: "在智能体之间交接",
			body: "用量达到上限，或者想听听第二意见？带上计划、对话记录和已修改的文件，在另一个智能体中继续。",
		},
		{
			title: "发布前先审查",
			body: "在同一个地方查看每个改动的文件和 diff，选择要提交的内容，推送并创建拉取请求。",
		},
		{
			title: "本地、云端或手机",
			body: "在你的电脑上运行，或把会话移到隔离的云端计算机，然后在手机上随时跟进并接收通知。",
		},
	],
	pillarsTitle: "从头到尾，由你掌控。",
	pillarsBody: "你的智能体，你的订阅，你的代码。Zuse 是让它们井然有序的开源层。",
	pillars: [
		{
			title: "开源",
			body: "采用 AGPL-3.0 许可，公开开发。每一行代码都可以阅读、自行运行，也欢迎提交补丁。",
		},
		{
			title: "模型用量不加价",
			body: "用你已经付费的 Claude、Codex 或 Gemini 套餐登录。Zuse 从不转售 Token。",
		},
		{
			title: "默认隔离",
			body: "每个任务在本地都有自己的 worktree，或为你连接的仓库分配一台全新的云端计算机。",
		},
		{
			title: "随处可用",
			body: "macOS、Windows 和 Linux，浏览器中的云端会话，还有可随时跟进的 iPhone 和 Android 应用。",
		},
	],
	faqTitle: "常见问题",
	faqMore: ["更多内容请查看", "文档", "或 ", "。"],
	finalTitle: "你的下一个拉取请求，从这里开始。",
	finalBody: "在你自己的电脑上免费使用。Zuse Cloud 首周仅需 $1。",
	pricing: "查看定价",
};

const zhHant: LandingCopy = {
	badge: "Zuse Cloud 正處於 Beta 階段",
	title: "給程式開發代理的工作區。",
	subtitle:
		"平行執行 {agents}。在本機或雲端建置，審查每一處變更，隨時隨地發布。",
	docs: "閱讀文件",
	delegateEyebrow: "Zuse Cloud",
	delegateTitle: "隨處委派，處處交付。",
	delegateBody:
		"在 Slack、Linear 或 GitHub 中 @zuse。你的程式代理會接手後續工作：在雲端執行，並交付可供審查的變更，即使筆電已經闔上。",
	delegateCards: [
		{
			title: "隨處指派",
			body: "Slack、Linear、GitHub、GitLab 或手機。在工作所在之處直接提出。",
		},
		{
			title: "任何代理，在雲端執行",
			body: "Claude Code、Codex、Gemini 或 OpenCode，各自在全新的 Linux 電腦上執行。",
		},
		{
			title: "審查交回的成果",
			body: "附有摘要且檢查全數通過的拉取請求。合併、留言，或退回重做。",
		},
	],
	platformEyebrow: "平台",
	platformTitle: "圍繞代理的一切，皆已內建。",
	platformBody: "把工作排入排程，連接團隊已在使用的工具，在雲端或手機上繼續進行。",
	platformTiles: [
		{
			title: "自動化",
			body: "依排程、Webhook 或新議題觸發代理。Zuse 備妥工作區、完成工作並回報結果。",
		},
		{
			title: "外掛",
			body: "Slack、Linear、GitHub、Notion、Sentry 等。代理開工前會先讀工單、對話與錯誤。",
		},
		{
			title: "Zappers",
			body: "把一個目標拆成多個執行緒交給你的代理，只在需要你時才通知你的協調者。",
		},
		{
			title: "iOS 與 Android",
			body: "在手機上追蹤每次執行。完成時收到通知，核准需要你確認的操作，隨時隨地合併。",
		},
	],
	workflowTitle: "一個下午，完成好幾天的工作。",
	workflowBody:
		"輸入一個提示，產出一個審查過的拉取要求。Zuse 把工作分配給你的代理，讓每個代理在各自的 worktree 中工作，並在結果交到你手上之前完成檢查。",
	quickstart: "閱讀快速入門",
	tabsTitle: "一個儲存庫，多個代理，上下文不遺失。",
	tabsBody: "看看背後如何運作。點選任一項目即可重新播放。",
	tabs: [
		{
			title: "平行執行代理",
			body: "每個任務都有自己的分支和 Git worktree，多個代理可以在同一個儲存庫中工作，互不干擾。",
		},
		{
			title: "在代理之間交接",
			body: "用量達到上限，或想聽聽第二意見？帶著計畫、對話紀錄和已修改的檔案，在另一個代理中繼續。",
		},
		{
			title: "發布前先審查",
			body: "在同一個地方查看每個變更的檔案和 diff，選擇要提交的內容，推送並開啟拉取要求。",
		},
		{
			title: "本機、雲端或手機",
			body: "在你的電腦上執行，或把對話移到隔離的雲端電腦，然後在手機上隨時跟進並接收通知。",
		},
	],
	pillarsTitle: "從頭到尾，由你掌控。",
	pillarsBody: "你的代理、你的訂閱、你的程式碼。Zuse 是讓它們井然有序的開源層。",
	pillars: [
		{
			title: "開源",
			body: "採用 AGPL-3.0 授權，公開開發。每一行程式碼都能閱讀、自行執行，也歡迎提交修補。",
		},
		{
			title: "模型用量不加價",
			body: "用你已經付費的 Claude、Codex 或 Gemini 方案登入。Zuse 從不轉售 Token。",
		},
		{
			title: "預設隔離",
			body: "每個任務在本機都有自己的 worktree，或為你連接的儲存庫配置一台全新的雲端電腦。",
		},
		{
			title: "隨處可用",
			body: "macOS、Windows 和 Linux，瀏覽器中的雲端對話，還有可隨時跟進的 iPhone 和 Android App。",
		},
	],
	faqTitle: "常見問題",
	faqMore: ["更多內容請參閱", "文件", "或 ", "。"],
	finalTitle: "你的下一個拉取請求，從這裡開始。",
	finalBody: "在你自己的電腦上免費使用。Zuse Cloud 首週只要 $1。",
	pricing: "查看定價",
};

const ja: LandingCopy = {
	badge: "Zuse Cloud ベータ版公開中",
	// Zero-width spaces mark where the headline may wrap, so the long katakana
	// words never split mid-word at the hero's size.
	title: "コーディング\u200bエージェントの\u200bワークスペース",
	subtitle:
		"{agents} を並列で実行。ローカルでもクラウドでも開発し、すべての変更をレビューして、どこからでもリリースできます。",
	docs: "ドキュメントを読む",
	delegateEyebrow: "Zuse Cloud",
	delegateTitle: "どこからでも任せて、どこへでもリリース。",
	delegateBody:
		"Slack、Linear、GitHub で @zuse をタグ付け。あとはコーディングエージェントが引き受け、クラウドで動いてレビューできる変更を届けます。ノートPCを閉じていても大丈夫です。",
	delegateCards: [
		{
			title: "どこからでも依頼",
			body: "Slack、Linear、GitHub、GitLab、スマートフォン。作業がある場所でそのまま頼めます。",
		},
		{
			title: "どのエージェントも、クラウドで",
			body: "Claude Code、Codex、Gemini、OpenCode が、それぞれ新しい Linux コンピューターで動きます。",
		},
		{
			title: "返ってきた成果をレビュー",
			body: "要約付きでチェックも通ったプルリクエスト。マージ、コメント、差し戻しも自由です。",
		},
	],
	platformEyebrow: "プラットフォーム",
	platformTitle: "エージェントまわりのすべてを、最初から。",
	platformBody: "作業をスケジュールし、チームのツールとつなぎ、クラウドやスマートフォンから続けられます。",
	platformTiles: [
		{
			title: "オートメーション",
			body: "スケジュール、Webhook、新しい Issue でエージェントを起動。Zuse がワークスペースを用意し、作業して結果を報告します。",
		},
		{
			title: "プラグイン",
			body: "Slack、Linear、GitHub、Notion、Sentry など。エージェントは着手前にチケット、スレッド、エラーを読み込みます。",
		},
		{
			title: "Zappers",
			body: "目標をスレッドに分けてエージェントに任せ、必要なときだけ声をかけるオーケストレーター。",
		},
		{
			title: "iOS と Android",
			body: "すべての実行をスマートフォンで追えます。完了時に通知を受け、必要な承認をして、どこからでもマージできます。",
		},
	],
	workflowTitle: "数日分の仕事を、午後のうちに。",
	workflowBody:
		"プロンプトを 1 つ入れれば、レビュー済みのプルリクエストが返ってきます。Zuse は作業をエージェントに分担させ、それぞれを専用の worktree で動かし、結果を確認してからあなたに届けます。",
	quickstart: "クイックスタートを読む",
	tabsTitle: "リポジトリは 1 つ、エージェントは複数、コンテキストはそのまま。",
	tabsBody: "それを支える仕組みをご覧ください。どれかを選ぶと、もう一度再生できます。",
	tabs: [
		{
			title: "エージェントを並列実行",
			body: "タスクごとに専用のブランチと Git worktree を用意するので、複数のエージェントが 1 つのリポジトリで互いに干渉せずに作業できます。",
		},
		{
			title: "エージェント間で引き継ぎ",
			body: "利用上限に達したときや、別の意見が欲しいときは、プラン、トランスクリプト、変更したファイルを添えて別のエージェントで続けられます。",
		},
		{
			title: "リリース前にレビュー",
			body: "変更されたファイルと差分をすべて確認し、コミットに含めるものを選び、プッシュしてプルリクエストを作成するまでを 1 か所で行えます。",
		},
		{
			title: "ローカル、クラウド、スマートフォン",
			body: "手元のマシンで実行することも、スレッドを分離されたクラウドコンピューターに移すこともできます。進捗はスマートフォンで追いかけ、通知も受け取れます。",
		},
	],
	pillarsTitle: "最初から最後まで、あなたのもの。",
	pillarsBody:
		"エージェントも、サブスクリプションも、コードもあなたのもの。Zuse はそれらを整理しておくためのオープンソースのレイヤーです。",
	pillars: [
		{
			title: "オープンソース",
			body: "AGPL-3.0 で、開発もオープンに進めています。すべてのコードを読み、自分で動かし、パッチを送れます。",
		},
		{
			title: "トークンの上乗せなし",
			body: "すでに契約している Claude、Codex、Gemini のプランでサインインできます。Zuse がトークンを転売することはありません。",
		},
		{
			title: "標準で分離",
			body: "タスクごとに、ローカルでは専用の worktree を、接続したリポジトリにはまっさらなクラウドコンピューターを用意します。",
		},
		{
			title: "どこでも使える",
			body: "macOS、Windows、Linux、ブラウザーでのクラウドチャット、そして進捗を追える iPhone と Android。",
		},
	],
	faqTitle: "よくある質問",
	faqMore: ["詳しくは", "ドキュメント", "または ", " をご覧ください。"],
	finalTitle: "次のプルリクエストは、ここから。",
	finalBody: "手元のマシンでは無料。Zuse Cloud は最初の 1 週間 $1 です。",
	pricing: "料金を見る",
};

const ko: LandingCopy = {
	badge: "Zuse Cloud 베타 진행 중",
	title: "코딩 에이전트를 위한 워크스페이스.",
	subtitle:
		"{agents}를 병렬로 실행하세요. 로컬이나 클라우드에서 개발하고, 모든 변경을 검토하고, 어디서든 배포하세요.",
	docs: "문서 읽기",
	delegateEyebrow: "Zuse Cloud",
	delegateTitle: "어디서든 맡기고, 어디로든 배포하세요.",
	delegateBody:
		"Slack, Linear, GitHub에서 @zuse를 태그하세요. 그다음은 코딩 에이전트가 맡아 클라우드에서 실행하고, 검토할 수 있는 변경 사항을 전달합니다. 노트북을 덮어 두어도 됩니다.",
	delegateCards: [
		{
			title: "어디서든 맡기기",
			body: "Slack, Linear, GitHub, GitLab 또는 휴대폰. 작업이 있는 곳에서 바로 요청하세요.",
		},
		{
			title: "어떤 에이전트든, 클라우드에서",
			body: "Claude Code, Codex, Gemini, OpenCode가 각자 새 Linux 컴퓨터에서 실행됩니다.",
		},
		{
			title: "돌아온 결과 검토",
			body: "요약과 통과한 검사가 담긴 풀 리퀘스트. 병합하거나, 댓글을 달거나, 다시 보내세요.",
		},
	],
	platformEyebrow: "플랫폼",
	platformTitle: "에이전트에 필요한 모든 것, 기본 내장.",
	platformBody: "작업을 일정에 맡기고, 팀이 쓰는 도구를 연결하고, 클라우드나 휴대폰에서 이어 가세요.",
	platformTiles: [
		{
			title: "자동화",
			body: "일정, 웹훅, 새 이슈로 에이전트를 실행하세요. Zuse가 작업 공간을 준비하고 작업한 뒤 결과를 알려 줍니다.",
		},
		{
			title: "플러그인",
			body: "Slack, Linear, GitHub, Notion, Sentry 등. 에이전트는 시작 전에 티켓, 스레드, 오류를 읽습니다.",
		},
		{
			title: "Zappers",
			body: "목표를 스레드로 나눠 에이전트에게 맡기고, 필요할 때만 알려 주는 오케스트레이터.",
		},
		{
			title: "iOS와 Android",
			body: "휴대폰에서 모든 실행을 따라가세요. 완료되면 알림을 받고, 필요한 승인을 하고, 어디서든 병합하세요.",
		},
	],
	workflowTitle: "며칠 걸릴 일을 오후 한나절에.",
	workflowBody:
		"프롬프트 하나를 넣으면 검토를 마친 풀 리퀘스트가 나옵니다. Zuse는 작업을 여러 에이전트에 나누고, 각 에이전트를 자체 worktree에서 실행하며, 결과가 전달되기 전에 확인합니다.",
	quickstart: "빠른 시작 가이드 읽기",
	tabsTitle: "저장소 하나, 에이전트 여럿, 컨텍스트는 그대로.",
	tabsBody: "이 모든 것을 가능하게 하는 기능을 살펴보세요. 항목을 선택하면 다시 재생됩니다.",
	tabs: [
		{
			title: "에이전트 병렬 실행",
			body: "모든 작업에 자체 브랜치와 Git worktree가 주어지므로, 여러 에이전트가 하나의 저장소에서 서로 충돌하지 않고 작업할 수 있습니다.",
		},
		{
			title: "에이전트 간 인계",
			body: "사용 한도에 도달했거나 다른 의견이 필요하신가요? 계획, 대화 기록, 변경된 파일을 그대로 가지고 다른 에이전트에서 이어서 작업하세요.",
		},
		{
			title: "배포 전에 검토",
			body: "변경된 모든 파일과 diff를 확인하고, 커밋에 넣을 항목을 고르고, 푸시한 뒤 풀 리퀘스트를 여는 것까지 한곳에서 처리하세요.",
		},
		{
			title: "로컬, 클라우드, 휴대폰",
			body: "내 컴퓨터에서 실행하거나 스레드를 격리된 클라우드 컴퓨터로 옮긴 뒤, 휴대폰으로 진행 상황을 확인하고 알림을 받으세요.",
		},
	],
	pillarsTitle: "처음부터 끝까지, 온전히 내 것.",
	pillarsBody: "내 에이전트, 내 구독, 내 코드. Zuse는 이 모두를 정돈해 주는 오픈 소스 레이어입니다.",
	pillars: [
		{
			title: "오픈 소스",
			body: "AGPL-3.0 라이선스로 공개 개발합니다. 모든 코드를 읽고, 직접 실행하고, 패치를 보내세요.",
		},
		{
			title: "토큰 마크업 없음",
			body: "이미 결제 중인 Claude, Codex, Gemini 요금제로 로그인하세요. Zuse는 토큰을 재판매하지 않습니다.",
		},
		{
			title: "기본으로 격리",
			body: "모든 작업에 로컬에서는 전용 worktree가, 연결한 저장소에는 새 클라우드 컴퓨터가 주어집니다.",
		},
		{
			title: "어디서 일하든",
			body: "macOS, Windows, Linux, 브라우저의 클라우드 채팅, 그리고 진행 상황을 따라가는 iPhone과 Android.",
		},
	],
	faqTitle: "자주 묻는 질문",
	faqMore: ["더 자세한 내용은 ", "문서", " 또는 ", "에서 확인하세요."],
	finalTitle: "다음 풀 리퀘스트는 여기서 시작됩니다.",
	finalBody: "내 컴퓨터에서는 무료. Zuse Cloud는 첫 주 $1입니다.",
	pricing: "요금 보기",
};

export const LANDING_TRANSLATIONS: Partial<Record<WebsiteLocale, LandingCopy>> = {
	fr,
	de,
	"zh-Hans": zhHans,
	"zh-Hant": zhHant,
	ja,
	ko,
} satisfies Record<Exclude<WebsiteLocale, "en">, LandingCopy>;
