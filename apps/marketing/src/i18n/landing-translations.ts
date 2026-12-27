import type { LandingCopy } from "./landing";
import type { WebsiteLocale } from "./registry";

/**
 * The landing page's visible copy in every shipped language. Terminology
 * follows the website catalogs in src/i18n/locales so the page reads the same
 * as its metadata and FAQ. Product names stay in English.
 */
const fr: LandingCopy = {
	badge: "Nouveau : Interns IA avec mémoire d'équipe partagée",
	title: "Des Interns IA pour votre équipe d'ingénierie.",
	subtitle:
		"Confiez-leur des tickets dans Slack, Linear ou GitHub. Ils travaillent avec {agents} sur leurs propres ordinateurs cloud et reviennent avec des pull requests à relire.",
	docs: "Lire la documentation",
	talkEyebrow: "Les Interns dans Slack",
	talkTitle: "Posez une question. Le problème est corrigé.",
	talkBody: "Mentionnez un Intern par son nom dans Slack. Il trouve la cause dans votre code, répond dans le fil et ouvre la pull request dès que vous donnez votre accord.",
	stories: [
		{
			title: "Demandez une fois. C'est fait chaque semaine.",
			body: "Dites à un Intern ce que vous voulez et quand. Il crée lui-même l'automatisation, fait le travail à chaque fois et ne dit rien quand il n'y a rien à signaler.",
		},
		{
			title: "Dites-le une fois à un Intern. Il s'en souvient.",
			body: "Chaque Intern note vos décisions et les habitudes de votre équipe, puis s'en sert des semaines plus tard. Ses notes sont des fichiers que vous pouvez lire, et les versions précédentes sont conservées.",
		},
		{
			title: "Il essaie la modification avant vous.",
			body: "Dans le cloud, le travail d'un Intern tourne sur son propre ordinateur Linux. Il peut lancer votre application et tester la modification dans un navigateur, et vous pouvez suivre l'écran en direct.",
		},
	],
	delegateEyebrow: "Comment ça marche",
	delegateTitle: "Confiez un ticket. Recevez une pull request.",
	delegateBody:
		"Taguez @zuse dans Slack ou Linear, ou @zusehq sur GitHub, comme vous briefez une nouvelle recrue. Un Intern lit le fil, choisit le bon agent et continue de travailler dans le cloud une fois votre ordinateur fermé.",
	delegateCards: [
		{
			title: "Briefez-les là où vous travaillez",
			body: "Slack, Linear, GitHub, GitLab ou votre téléphone. Écrivez la tâche là où elle se trouve déjà.",
		},
		{
			title: "Ils ont leur propre ordinateur",
			body: "Chaque tâche tourne sur un ordinateur Linux neuf, dans Claude Code, Codex, Gemini ou OpenCode.",
		},
		{
			title: "Vous relisez, ils corrigent",
			body: "Une pull request avec un résumé et des vérifications au vert. Fusionnez, commentez ou renvoyez-la pour une nouvelle passe.",
		},
	],
	platformEyebrow: "Toujours actifs",
	platformTitle: "Des Interns qui n'attendent pas qu'on leur demande.",
	platformBody:
		"Planifiez leur travail, laissez-les suivre les canaux de votre équipe et prenez des nouvelles depuis votre téléphone.",
	platformTiles: [
		{
			title: "Déclenché par tout",
			body: "Un planning, une nouvelle erreur Sentry, un webhook ou une branche de release. Un Intern prépare l'espace de travail, fait le travail et vous rend compte.",
		},
		{
			title: "Branchés sur vos outils",
			body: "Slack, Discord, Linear, GitHub, Notion, Sentry et plus encore. Ils lisent le ticket, le fil et l'erreur avant de commencer.",
		},
		{
			title: "Des objectifs, pas seulement des tickets",
			body: "Confiez un objectif entier à un Intern. Il découpe le travail en fils pour vos agents et ne vous sollicite qu'au besoin.",
		},
		{
			title: "Dans votre poche",
			body: "Suivez vos Interns depuis un iPhone ou un Android. Soyez notifié quand le travail est prêt, répondez à leurs questions et fusionnez de n'importe où.",
		},
	],
	workflowTitle: "Des jours de travail, bouclés en un après-midi.",
	workflowBody:
		"Un brief en entrée, une pull request relue en sortie. Le travail est réparti entre plusieurs agents, chacun dans son propre worktree, et vérifié avant de vous parvenir.",
	quickstart: "Lire le guide de démarrage",
	tabsTitle: "Regardez-les travailler. Intervenez à tout moment.",
	tabsBody: "Chaque Intern travaille sur sa propre branche dans l'app Zuse. Choisissez un élément pour le rejouer.",
	tabs: [
		{
			title: "Plusieurs à la fois",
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
	pillarsBody:
		"Vos Interns tournent sur les forfaits de modèles que vous payez déjà, avec du code que vous contrôlez. Zuse est la couche open source qui les gère.",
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
	finalTitle: "Votre premier Intern commence aujourd'hui.",
	finalBody: "Gratuit sur votre propre ordinateur. Zuse Cloud coûte 1 $ la première semaine.",
	pricing: "Voir les tarifs",
};

const de: LandingCopy = {
	badge: "Neu: KI-Interns mit geteiltem Team-Speicher",
	title: "KI-Interns für Ihr Engineering-Team.",
	subtitle:
		"Geben Sie ihnen Tickets in Slack, Linear oder GitHub. Sie arbeiten mit {agents} auf eigenen Cloud-Computern und kommen mit Pull Requests zurück, die Sie prüfen.",
	docs: "Zur Dokumentation",
	talkEyebrow: "Interns in Slack",
	talkTitle: "Frage stellen. Problem gelöst.",
	talkBody: "Erwähnen Sie einen Intern in Slack mit Namen. Er findet die Ursache in Ihrem Code, antwortet im Thread und öffnet den Pull Request, sobald Sie zustimmen.",
	stories: [
		{
			title: "Einmal bitten. Jede Woche erledigt.",
			body: "Sagen Sie einem Intern, was Sie wann brauchen. Er richtet die Automatisierung selbst ein, erledigt die Arbeit jedes Mal und meldet sich nicht, wenn es nichts zu sagen gibt.",
		},
		{
			title: "Einmal gesagt. Der Intern merkt es sich.",
			body: "Jeder Intern hält Ihre Entscheidungen und die Arbeitsweise Ihres Teams fest und nutzt sie noch Wochen später. Seine Notizen sind Dateien, die Sie lesen können, und frühere Versionen bleiben erhalten.",
		},
		{
			title: "Er probiert die Änderung vor Ihnen aus.",
			body: "In der Cloud läuft die Arbeit eines Interns auf einem eigenen Linux-Computer. Er kann Ihre App starten und die Änderung im Browser durchklicken, und Sie können live zusehen.",
		},
	],
	delegateEyebrow: "So funktioniert's",
	delegateTitle: "Ticket abgeben. Pull Request zurückbekommen.",
	delegateBody:
		"Markieren Sie @zuse in Slack oder Linear oder @zusehq auf GitHub, so wie Sie eine neue Kollegin oder einen neuen Kollegen einweisen. Ein Intern liest den Thread, wählt den passenden Agenten und arbeitet in der Cloud weiter, wenn Sie den Laptop zuklappen.",
	delegateCards: [
		{
			title: "Briefen Sie dort, wo Sie arbeiten",
			body: "Slack, Linear, GitHub, GitLab oder Ihr Telefon. Schreiben Sie die Aufgabe dort, wo sie schon liegt.",
		},
		{
			title: "Ein eigener Computer für jeden",
			body: "Jede Aufgabe läuft auf einem frischen Linux-Computer, in Claude Code, Codex, Gemini oder OpenCode.",
		},
		{
			title: "Sie prüfen, sie überarbeiten",
			body: "Ein Pull Request mit Zusammenfassung und grünen Checks. Mergen, kommentieren oder für eine weitere Runde zurückschicken.",
		},
	],
	platformEyebrow: "Immer im Einsatz",
	platformTitle: "Interns, die nicht erst gefragt werden müssen.",
	platformBody:
		"Geben Sie ihnen einen Zeitplan, lassen Sie sie die Kanäle Ihres Teams im Blick behalten und schauen Sie vom Telefon aus vorbei.",
	platformTiles: [
		{
			title: "Von allem ausgelöst",
			body: "Ein Zeitplan, ein neuer Sentry-Fehler, ein Webhook oder ein Release-Branch. Ein Intern richtet den Workspace ein, erledigt die Arbeit und meldet sich zurück.",
		},
		{
			title: "Mit Ihren Tools verbunden",
			body: "Slack, Discord, Linear, GitHub, Notion, Sentry und mehr. Sie lesen Ticket, Thread und Fehler, bevor sie loslegen.",
		},
		{
			title: "Ziele statt nur Tickets",
			body: "Geben Sie einem Intern ein ganzes Ziel. Er teilt die Arbeit in Threads für Ihre Agenten auf und meldet sich nur, wenn er Sie braucht.",
		},
		{
			title: "In Ihrer Tasche",
			body: "Behalten Sie Ihre Interns auf iPhone oder Android im Blick. Lassen Sie sich benachrichtigen, wenn Arbeit fertig ist, beantworten Sie ihre Fragen und mergen Sie von überall.",
		},
	],
	workflowTitle: "Tage an Arbeit, erledigt an einem Nachmittag.",
	workflowBody:
		"Ein Briefing rein, ein geprüfter Pull Request raus. Die Arbeit wird auf mehrere Agenten verteilt, jeder in seinem eigenen Worktree, und geprüft, bevor sie bei Ihnen ankommt.",
	quickstart: "Zum Schnellstart",
	tabsTitle: "Sehen Sie ihnen zu. Greifen Sie jederzeit ein.",
	tabsBody: "Jeder Intern arbeitet in der Zuse-App auf seinem eigenen Branch. Wählen Sie einen Teil aus, um ihn erneut abzuspielen.",
	tabs: [
		{
			title: "Viele gleichzeitig",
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
	pillarsBody:
		"Ihre Interns laufen mit den Modell-Abos, die Sie bereits bezahlen, auf Code, den Sie kontrollieren. Zuse ist die Open-Source-Schicht, die sie verwaltet.",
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
	finalTitle: "Ihr erster Intern fängt heute an.",
	finalBody: "Kostenlos auf Ihrem eigenen Rechner. Zuse Cloud kostet in der ersten Woche 1 $.",
	pricing: "Preise ansehen",
};

const zhHans: LandingCopy = {
	badge: "新功能：支持共享团队记忆的 AI Intern",
	title: "为工程团队配备 AI Intern。",
	subtitle:
		"在 Slack、Linear 或 GitHub 中把工单交给他们。他们在各自的云端电脑上用 {agents} 工作，完成后带回拉取请求供你审查。",
	docs: "阅读文档",
	talkEyebrow: "Slack 中的 Intern",
	talkTitle: "提出问题，直接修好。",
	talkBody: "在 Slack 中点名提及一个 Intern。它会在代码里找到原因，在对话中回复，并在你同意后创建拉取请求。",
	stories: [
		{
			title: "说一次，每周照做。",
			body: "告诉 Intern 你要什么、什么时候要。它会自己设置自动化，每次按时完成，没有新情况时不会打扰你。",
		},
		{
			title: "告诉 Intern 一次，它就会记住。",
			body: "每个 Intern 都会记下你的决定和团队的工作方式，几周后依然会用上。它的笔记是你可以查看的文件，并保留早先的版本。",
		},
		{
			title: "它会先替你试一遍改动。",
			body: "在云端，Intern 的工作运行在专属的 Linux 电脑上。它可以启动你的应用，在浏览器里逐步验证改动，你还能实时观看屏幕。",
		},
	],
	delegateEyebrow: "工作方式",
	delegateTitle: "交出一个工单，收回一个拉取请求。",
	delegateBody:
		"像给新同事布置任务一样，在 Slack 或 Linear 中 @zuse，在 GitHub 上 @zusehq。Intern 会读完对话，选好合适的智能体，在你合上笔记本后继续在云端工作。",
	delegateCards: [
		{
			title: "在你工作的地方布置任务",
			body: "Slack、Linear、GitHub、GitLab 或手机。在任务所在的地方直接写下来。",
		},
		{
			title: "他们有自己的电脑",
			body: "每个任务都在一台全新的 Linux 电脑上运行，使用 Claude Code、Codex、Gemini 或 OpenCode。",
		},
		{
			title: "你来审查，他们来改",
			body: "一个附带摘要且检查全部通过的拉取请求。合并、评论，或打回让他们再改一轮。",
		},
	],
	platformEyebrow: "始终在线",
	platformTitle: "不用催的 Intern。",
	platformBody: "给他们排好计划，让他们关注团队的频道，你在手机上随时查看进展。",
	platformTiles: [
		{
			title: "多种方式触发",
			body: "定时计划、新的 Sentry 报错、Webhook 或发布分支。Intern 准备好工作区，完成工作并回报结果。",
		},
		{
			title: "接入你的工具",
			body: "Slack、Discord、Linear、GitHub、Notion、Sentry 等。他们开工前会先读工单、对话和报错。",
		},
		{
			title: "不只是工单，还有目标",
			body: "把一整个目标交给 Intern。它会把工作拆成多个线程分给你的智能体，只在需要你时才提醒你。",
		},
		{
			title: "装进口袋",
			body: "在 iPhone 或 Android 上查看你的 Intern。工作完成时收到通知，回答他们的问题，随时随地合并。",
		},
	],
	workflowTitle: "几天的工作，一个下午完成。",
	workflowBody:
		"输入一份任务说明，得到一个审查过的拉取请求。工作被分给多个智能体，各自在独立的 worktree 中进行，并在交到你手上之前完成检查。",
	quickstart: "阅读快速入门",
	tabsTitle: "看着他们工作，随时介入。",
	tabsBody: "每个 Intern 都在 Zuse 应用中自己的分支上工作。点选任意一项即可重新播放。",
	tabs: [
		{
			title: "多个同时进行",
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
	pillarsBody: "你的 Intern 使用你已经付费的模型套餐，处理由你掌控的代码。Zuse 是管理它们的开源层。",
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
	finalTitle: "你的第一个 Intern，今天上岗。",
	finalBody: "在你自己的电脑上免费使用。Zuse Cloud 首周仅需 $1。",
	pricing: "查看定价",
};

const zhHant: LandingCopy = {
	badge: "新功能：支援共享團隊記憶的 AI Intern",
	title: "為工程團隊配備 AI Intern。",
	subtitle:
		"在 Slack、Linear 或 GitHub 中把工單交給他們。他們在各自的雲端電腦上用 {agents} 工作，完成後帶回拉取要求供你審查。",
	docs: "閱讀文件",
	talkEyebrow: "Slack 中的 Intern",
	talkTitle: "提出問題，直接修好。",
	talkBody: "在 Slack 中點名提及一個 Intern。它會在程式碼裡找到原因，在對話中回覆，並在你同意後建立拉取要求。",
	stories: [
		{
			title: "說一次，每週照做。",
			body: "告訴 Intern 你要什麼、什麼時候要。它會自己設定自動化，每次準時完成，沒有新狀況時不會打擾你。",
		},
		{
			title: "告訴 Intern 一次，它就會記住。",
			body: "每個 Intern 都會記下你的決定和團隊的工作方式，幾週後依然會用上。它的筆記是你可以查看的檔案，並保留先前的版本。",
		},
		{
			title: "它會先替你試一遍變更。",
			body: "在雲端，Intern 的工作在專屬的 Linux 電腦上執行。它可以啟動你的應用程式，在瀏覽器裡逐步驗證變更，你還能即時觀看螢幕。",
		},
	],
	delegateEyebrow: "運作方式",
	delegateTitle: "交出一張工單，收回一個拉取要求。",
	delegateBody:
		"像交代新同事一樣，在 Slack 或 Linear 中 @zuse，在 GitHub 上 @zusehq。Intern 會讀完對話，選好合適的代理，在你闔上筆電後繼續在雲端工作。",
	delegateCards: [
		{
			title: "在你工作的地方交代任務",
			body: "Slack、Linear、GitHub、GitLab 或手機。在任務所在之處直接寫下來。",
		},
		{
			title: "他們有自己的電腦",
			body: "每個任務都在一台全新的 Linux 電腦上執行，使用 Claude Code、Codex、Gemini 或 OpenCode。",
		},
		{
			title: "你來審查，他們來改",
			body: "附有摘要且檢查全數通過的拉取要求。合併、留言，或退回讓他們再改一輪。",
		},
	],
	platformEyebrow: "隨時待命",
	platformTitle: "不用催的 Intern。",
	platformBody: "替他們排好排程，讓他們關注團隊的頻道，你在手機上隨時查看進度。",
	platformTiles: [
		{
			title: "多種方式觸發",
			body: "排程、新的 Sentry 錯誤、Webhook 或發布分支。Intern 備妥工作區、完成工作並回報結果。",
		},
		{
			title: "接上你的工具",
			body: "Slack、Discord、Linear、GitHub、Notion、Sentry 等。他們開工前會先讀工單、對話與錯誤。",
		},
		{
			title: "不只是工單，還有目標",
			body: "把一整個目標交給 Intern。它會把工作拆成多個執行緒分給你的代理，只在需要你時才通知你。",
		},
		{
			title: "放進口袋",
			body: "在 iPhone 或 Android 上查看你的 Intern。工作完成時收到通知，回答他們的問題，隨時隨地合併。",
		},
	],
	workflowTitle: "好幾天的工作，一個下午完成。",
	workflowBody:
		"輸入一份任務說明，產出一個審查過的拉取要求。工作會分給多個代理，各自在獨立的 worktree 中進行，並在交到你手上之前完成檢查。",
	quickstart: "閱讀快速入門",
	tabsTitle: "看著他們工作，隨時介入。",
	tabsBody: "每個 Intern 都在 Zuse App 中自己的分支上工作。點選任一項目即可重新播放。",
	tabs: [
		{
			title: "多個同時進行",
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
	pillarsBody: "你的 Intern 使用你已經付費的模型方案，處理由你掌控的程式碼。Zuse 是管理它們的開源層。",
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
	finalTitle: "你的第一個 Intern，今天上工。",
	finalBody: "在你自己的電腦上免費使用。Zuse Cloud 首週只要 $1。",
	pricing: "查看定價",
};

const ja: LandingCopy = {
	badge: "新機能：共有チームメモリを備えた AI Intern",
	// Zero-width spaces mark where the headline may wrap, so the long katakana
	// words never split mid-word at the hero's size.
	title: "エンジニアリング\u200bチームの\u200bための\u200bAI Intern",
	subtitle:
		"Slack、Linear、GitHub でチケットを渡すだけ。専用のクラウドコンピューターで {agents} を使って作業し、レビュー用のプルリクエストを持って戻ってきます。",
	docs: "ドキュメントを読む",
	talkEyebrow: "Slack の Intern",
	talkTitle: "質問すれば、修正まで。",
	talkBody: "Slack で Intern を名前でメンションすると、コードから原因を見つけてスレッドで答え、承認すればプルリクエストを作成します。",
	stories: [
		{
			title: "一度頼めば、毎週続く。",
			body: "何をいつしてほしいかを Intern に伝えるだけ。自動化を自分で設定し、毎回作業をこなし、報告することがなければ何も投稿しません。",
		},
		{
			title: "一度伝えれば、Intern は覚えている。",
			body: "Intern はあなたの決定やチームの進め方を書き留め、数週間後の作業にも生かします。メモはいつでも読めるファイルで、以前のバージョンも残ります。",
		},
		{
			title: "あなたより先に、変更を試す。",
			body: "クラウドでは、Intern の作業は専用の Linux コンピューターで動きます。アプリを起動し、ブラウザーで変更を確認できます。その画面はライブで見られます。",
		},
	],
	delegateEyebrow: "仕組み",
	delegateTitle: "チケットを渡せば、プルリクエストが返ってくる。",
	delegateBody:
		"新しく入ったメンバーに頼むように、Slack や Linear では @zuse、GitHub では @zusehq をタグ付け。Intern がスレッドを読み、適切なエージェントを選び、ノートPCを閉じたあともクラウドで作業を続けます。",
	delegateCards: [
		{
			title: "いつもの場所で依頼",
			body: "Slack、Linear、GitHub、GitLab、スマートフォン。タスクがすでにある場所にそのまま書けます。",
		},
		{
			title: "専用のコンピューター付き",
			body: "すべてのタスクが新しい Linux コンピューター上で、Claude Code、Codex、Gemini、OpenCode を使って動きます。",
		},
		{
			title: "あなたがレビューし、Intern が直す",
			body: "要約付きでチェックも通ったプルリクエスト。マージ、コメント、もう一度やり直しの差し戻しも自由です。",
		},
	],
	platformEyebrow: "常時稼働",
	platformTitle: "頼まれるのを待たない Intern。",
	platformBody: "スケジュールを組み、チームのチャンネルを見守らせ、スマートフォンから様子を確認できます。",
	platformTiles: [
		{
			title: "きっかけはいろいろ",
			body: "スケジュール、新しい Sentry のエラー、Webhook、リリースブランチ。Intern がワークスペースを用意し、作業して結果を報告します。",
		},
		{
			title: "いつものツールと連携",
			body: "Slack、Discord、Linear、GitHub、Notion、Sentry など。着手前にチケット、スレッド、エラーを読み込みます。",
		},
		{
			title: "チケットだけでなく、目標も",
			body: "Intern に目標をまるごと任せましょう。作業をスレッドに分けてエージェントに割り振り、必要なときだけ声をかけてきます。",
		},
		{
			title: "ポケットの中に",
			body: "iPhone や Android から Intern の様子を確認。作業が仕上がると通知が届き、質問に答えて、どこからでもマージできます。",
		},
	],
	workflowTitle: "数日分の仕事を、午後のうちに。",
	workflowBody:
		"依頼を 1 つ入れれば、レビュー済みのプルリクエストが返ってきます。作業は複数のエージェントに分担され、それぞれ専用の worktree で進み、あなたに届く前に確認されます。",
	quickstart: "クイックスタートを読む",
	tabsTitle: "作業を見守り、いつでも口を出せる。",
	tabsBody: "どの Intern も Zuse アプリの中で専用のブランチで作業します。どれかを選ぶと、もう一度再生できます。",
	tabs: [
		{
			title: "複数を同時に",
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
		"Intern は、すでに契約しているモデルのプランで、あなたが管理するコードを相手に動きます。Zuse はそれらを管理するオープンソースのレイヤーです。",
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
	finalTitle: "最初の Intern は、今日から働きます。",
	finalBody: "自分のコンピューターでは無料。Zuse Cloud は最初の 1 週間 $1 です。",
	pricing: "料金を見る",
};

const ko: LandingCopy = {
	badge: "신규: 공유 팀 메모리를 갖춘 AI Intern",
	title: "엔지니어링 팀을 위한 AI Intern.",
	subtitle:
		"Slack, Linear, GitHub에서 티켓을 맡기세요. 각자의 클라우드 컴퓨터에서 {agents}로 작업하고, 검토할 풀 리퀘스트를 가지고 돌아옵니다.",
	docs: "문서 읽기",
	talkEyebrow: "Slack 속 Intern",
	talkTitle: "질문하면 수정까지.",
	talkBody: "Slack에서 Intern을 이름으로 멘션하세요. 코드에서 원인을 찾아 스레드에 답하고, 승인하면 풀 리퀘스트를 엽니다.",
	stories: [
		{
			title: "한 번 부탁하면 매주 해냅니다.",
			body: "무엇을 언제 원하는지 Intern에게 말하세요. 자동화를 직접 설정하고 매번 작업을 처리하며, 알릴 내용이 없으면 조용히 있습니다.",
		},
		{
			title: "한 번 말하면 Intern은 기억합니다.",
			body: "Intern은 여러분의 결정과 팀의 업무 방식을 적어 두고 몇 주 뒤에도 활용합니다. 메모는 직접 읽을 수 있는 파일이며 이전 버전도 보관됩니다.",
		},
		{
			title: "변경 사항을 먼저 사용해 봅니다.",
			body: "클라우드에서 Intern의 작업은 전용 Linux 컴퓨터에서 실행됩니다. 앱을 실행하고 브라우저에서 변경 사항을 확인할 수 있으며, 그 화면을 실시간으로 볼 수 있습니다.",
		},
	],
	delegateEyebrow: "작동 방식",
	delegateTitle: "티켓을 넘기면, 풀 리퀘스트가 돌아옵니다.",
	delegateBody:
		"새로 온 팀원에게 설명하듯 Slack과 Linear에서는 @zuse를, GitHub에서는 @zusehq를 태그하세요. Intern이 스레드를 읽고, 알맞은 에이전트를 고르고, 노트북을 덮은 뒤에도 클라우드에서 계속 작업합니다.",
	delegateCards: [
		{
			title: "일하는 곳에서 맡기기",
			body: "Slack, Linear, GitHub, GitLab 또는 휴대폰. 작업이 이미 있는 곳에 그대로 적으세요.",
		},
		{
			title: "각자 전용 컴퓨터",
			body: "모든 작업이 새 Linux 컴퓨터에서 Claude Code, Codex, Gemini 또는 OpenCode로 실행됩니다.",
		},
		{
			title: "내가 검토하고, Intern이 고치고",
			body: "요약과 통과한 검사가 담긴 풀 리퀘스트. 병합하거나, 댓글을 달거나, 한 번 더 손보도록 돌려보내세요.",
		},
	],
	platformEyebrow: "항상 켜져 있는",
	platformTitle: "시키기 전에 움직이는 Intern.",
	platformBody: "일정을 정해 주고, 팀 채널을 지켜보게 하고, 휴대폰으로 확인하세요.",
	platformTiles: [
		{
			title: "무엇으로든 시작",
			body: "일정, 새 Sentry 오류, 웹훅 또는 릴리스 브랜치. Intern이 작업 공간을 준비하고 작업한 뒤 결과를 알려 줍니다.",
		},
		{
			title: "쓰는 도구와 연결",
			body: "Slack, Discord, Linear, GitHub, Notion, Sentry 등. 시작하기 전에 티켓, 스레드, 오류를 먼저 읽습니다.",
		},
		{
			title: "티켓을 넘어 목표까지",
			body: "Intern에게 목표 전체를 맡기세요. 작업을 스레드로 나눠 에이전트에게 배분하고, 필요할 때만 알려 줍니다.",
		},
		{
			title: "주머니 속에",
			body: "iPhone이나 Android에서 Intern을 확인하세요. 작업이 준비되면 알림을 받고, 질문에 답하고, 어디서든 병합하세요.",
		},
	],
	workflowTitle: "며칠 걸릴 일을 오후 한나절에.",
	workflowBody:
		"요청 하나를 넣으면 검토를 마친 풀 리퀘스트가 나옵니다. 작업은 여러 에이전트에 나뉘어 각자의 worktree에서 진행되고, 전달되기 전에 확인을 거칩니다.",
	quickstart: "빠른 시작 가이드 읽기",
	tabsTitle: "일하는 모습을 지켜보고, 언제든 끼어드세요.",
	tabsBody: "모든 Intern은 Zuse 앱에서 자기 브랜치로 작업합니다. 항목을 선택하면 다시 재생됩니다.",
	tabs: [
		{
			title: "여럿을 동시에",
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
	pillarsBody:
		"Intern은 이미 결제 중인 모델 요금제로, 내가 관리하는 코드 위에서 일합니다. Zuse는 이들을 관리하는 오픈 소스 레이어입니다.",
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
	finalTitle: "첫 Intern이 오늘 출근합니다.",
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
