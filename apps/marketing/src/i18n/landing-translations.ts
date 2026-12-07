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
		"Exécutez Claude Code, Codex et Gemini côte à côte, chacun sur sa propre branche. Relisez chaque modification, puis livrez-la depuis votre bureau ou votre téléphone.",
	docs: "Lire la documentation",
	agentsLabel: "Compatible avec les agents que vous utilisez déjà",
	anyAcp: "+ tout agent ACP",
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
	tryTitle: "Confiez une tâche à plusieurs agents.",
	tryBody:
		"Choisissez vos agents et une tâche, puis appuyez sur Lancer. Chacun travaille sur sa propre branche : vous gardez le meilleur résultat et écartez le reste.",
	playground: {
		agents: "Agents",
		task: "Tâche",
		tasks: [
			"Corriger le test d'upload instable",
			"Ajouter une limite de débit à l'API",
			"Migrer la page des paramètres vers React 19",
		],
		runOne: "Lancer 1 agent",
		runMany: "Lancer {n} agents",
		stop: "Arrêter",
		again: "Autre tâche",
		steps: ["Lecture du code", "Écriture de la modification", "Exécution des tests", "Prêt pour la relecture"],
		waiting: "En attente d'une tâche",
		working: "En cours…",
		worktree: "Worktree dédié",
	},
	pillarsTitle: "À vous, de bout en bout.",
	pillarsBody: "Vos agents, vos abonnements, votre code. Zuse est la couche open source qui les garde organisés.",
	star: "Mettre une étoile sur GitHub",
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
	finalTitle: "Lancez vos agents dès aujourd'hui.",
	finalBody: "Gratuit sur votre machine. Zuse Cloud coûte 1 $ la première semaine.",
	pricing: "Voir les tarifs",
};

const de: LandingCopy = {
	badge: "Zuse Cloud ist in der Beta",
	title: "Der Workspace für Ihre Coding-Agenten.",
	subtitle:
		"Führen Sie Claude Code, Codex und Gemini nebeneinander aus, jeden auf seinem eigenen Branch. Prüfen Sie jede Änderung und liefern Sie sie aus – vom Schreibtisch oder vom Smartphone.",
	docs: "Zur Dokumentation",
	agentsLabel: "Funktioniert mit den Agenten, die Sie schon nutzen",
	anyAcp: "+ jeder ACP-Agent",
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
	tryTitle: "Eine Aufgabe, mehrere Agenten.",
	tryBody:
		"Wählen Sie Agenten und eine Aufgabe und klicken Sie auf Starten. Jeder arbeitet auf seinem eigenen Branch – Sie behalten das beste Ergebnis und verwerfen den Rest.",
	playground: {
		agents: "Agenten",
		task: "Aufgabe",
		tasks: [
			"Den instabilen Upload-Test reparieren",
			"Rate Limiting für die API hinzufügen",
			"Die Einstellungsseite auf React 19 migrieren",
		],
		runOne: "1 Agent starten",
		runMany: "{n} Agenten starten",
		stop: "Stoppen",
		again: "Andere Aufgabe",
		steps: ["Codebasis lesen", "Änderung schreiben", "Tests ausführen", "Bereit zum Review"],
		waiting: "Wartet auf eine Aufgabe",
		working: "Arbeitet…",
		worktree: "Eigener Worktree",
	},
	pillarsTitle: "Alles in Ihrer Hand.",
	pillarsBody: "Ihre Agenten, Ihre Abonnements, Ihr Code. Zuse ist die Open-Source-Schicht, die alles geordnet hält.",
	star: "Auf GitHub einen Stern geben",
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
	finalTitle: "Starten Sie Ihre Agenten noch heute.",
	finalBody: "Kostenlos auf Ihrem Rechner. Zuse Cloud kostet in der ersten Woche 1 $.",
	pricing: "Preise ansehen",
};

const zhHans: LandingCopy = {
	badge: "Zuse Cloud 正处于 Beta 阶段",
	title: "给编程智能体用的工作区。",
	subtitle:
		"让 Claude Code、Codex 和 Gemini 并排运行，各自在独立的分支上工作。审查每一处改动，然后在电脑或手机上直接发布。",
	docs: "阅读文档",
	agentsLabel: "支持你正在使用的智能体",
	anyAcp: "+ 任意 ACP 智能体",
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
	tryTitle: "把一个任务交给多个智能体。",
	tryBody: "选择智能体和任务，然后点击运行。每个智能体都在自己的分支上工作，你保留最好的结果，舍弃其余的。",
	playground: {
		agents: "智能体",
		task: "任务",
		tasks: ["修复不稳定的上传测试", "为 API 添加限流", "将设置页面迁移到 React 19"],
		runOne: "运行 1 个智能体",
		runMany: "运行 {n} 个智能体",
		stop: "停止",
		again: "换个任务",
		steps: ["阅读代码库", "编写改动", "运行测试", "等待审查"],
		waiting: "等待任务",
		working: "工作中…",
		worktree: "独立 worktree",
	},
	pillarsTitle: "从头到尾，由你掌控。",
	pillarsBody: "你的智能体，你的订阅，你的代码。Zuse 是让它们井然有序的开源层。",
	star: "在 GitHub 上点 Star",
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
	finalTitle: "今天就让你的智能体跑起来。",
	finalBody: "在你自己的电脑上免费使用。Zuse Cloud 首周仅需 $1。",
	pricing: "查看定价",
};

const zhHant: LandingCopy = {
	badge: "Zuse Cloud 正處於 Beta 階段",
	title: "給程式開發代理的工作區。",
	subtitle:
		"讓 Claude Code、Codex 和 Gemini 並排執行，各自在獨立的分支上工作。審查每一處變更，再從電腦或手機直接發布。",
	docs: "閱讀文件",
	agentsLabel: "支援你正在使用的代理",
	anyAcp: "+ 任何 ACP 代理",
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
	tryTitle: "把一個任務交給多個代理。",
	tryBody: "選擇代理和任務，然後按下執行。每個代理都在自己的分支上工作，你保留最好的結果，捨棄其餘的。",
	playground: {
		agents: "代理",
		task: "任務",
		tasks: ["修正不穩定的上傳測試", "為 API 加入速率限制", "將設定頁面遷移到 React 19"],
		runOne: "執行 1 個代理",
		runMany: "執行 {n} 個代理",
		stop: "停止",
		again: "換個任務",
		steps: ["閱讀程式碼庫", "撰寫變更", "執行測試", "等待審查"],
		waiting: "等待任務",
		working: "工作中…",
		worktree: "獨立 worktree",
	},
	pillarsTitle: "從頭到尾，由你掌控。",
	pillarsBody: "你的代理、你的訂閱、你的程式碼。Zuse 是讓它們井然有序的開源層。",
	star: "在 GitHub 上按 Star",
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
	finalTitle: "今天就讓你的代理動起來。",
	finalBody: "在你自己的電腦上免費使用。Zuse Cloud 首週只要 $1。",
	pricing: "查看定價",
};

const ja: LandingCopy = {
	badge: "Zuse Cloud ベータ版公開中",
	// Zero-width spaces mark where the headline may wrap, so the long katakana
	// words never split mid-word at the hero's size.
	title: "コーディング\u200bエージェントの\u200bワークスペース",
	subtitle:
		"Claude Code、Codex、Gemini を並べて動かし、それぞれ専用のブランチで作業させましょう。すべての変更をレビューしたら、デスクからでもスマートフォンからでもリリースできます。",
	docs: "ドキュメントを読む",
	agentsLabel: "いつものエージェントがそのまま使えます",
	anyAcp: "+ あらゆる ACP エージェント",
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
	tryTitle: "1 つのタスクを複数のエージェントに。",
	tryBody:
		"エージェントとタスクを選んで「実行」を押してください。それぞれが専用のブランチで作業するので、一番良い結果だけを残して、残りは捨てられます。",
	playground: {
		agents: "エージェント",
		task: "タスク",
		tasks: ["不安定なアップロードテストを修正", "API にレート制限を追加", "設定ページを React 19 に移行"],
		runOne: "エージェントを 1 個実行",
		runMany: "エージェントを {n} 個実行",
		stop: "停止",
		again: "別のタスクで試す",
		steps: ["コードベースを読み込み中", "変更を作成中", "テストを実行中", "レビュー待ち"],
		waiting: "タスクを待っています",
		working: "作業中…",
		worktree: "専用 worktree",
	},
	pillarsTitle: "最初から最後まで、あなたのもの。",
	pillarsBody:
		"エージェントも、サブスクリプションも、コードもあなたのもの。Zuse はそれらを整理しておくためのオープンソースのレイヤーです。",
	star: "GitHub でスターする",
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
	finalTitle: "今日から、エージェントを動かそう。",
	finalBody: "手元のマシンでは無料。Zuse Cloud は最初の 1 週間 $1 です。",
	pricing: "料金を見る",
};

const ko: LandingCopy = {
	badge: "Zuse Cloud 베타 진행 중",
	title: "코딩 에이전트를 위한 워크스페이스.",
	subtitle:
		"Claude Code, Codex, Gemini를 나란히 실행하고 각각 자체 브랜치에서 작업하게 하세요. 모든 변경 사항을 검토한 뒤 책상에서든 휴대폰에서든 바로 배포하세요.",
	docs: "문서 읽기",
	agentsLabel: "이미 쓰고 있는 에이전트와 함께 작동합니다",
	anyAcp: "+ 모든 ACP 에이전트",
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
	tryTitle: "하나의 작업을 여러 에이전트에게.",
	tryBody:
		"에이전트와 작업을 고른 뒤 실행을 누르세요. 각 에이전트가 자체 브랜치에서 작업하므로 가장 좋은 결과만 남기고 나머지는 버리면 됩니다.",
	playground: {
		agents: "에이전트",
		task: "작업",
		tasks: ["불안정한 업로드 테스트 수정", "API에 속도 제한 추가", "설정 페이지를 React 19로 마이그레이션"],
		runOne: "에이전트 1개 실행",
		runMany: "에이전트 {n}개 실행",
		stop: "중지",
		again: "다른 작업 해보기",
		steps: ["코드베이스 읽는 중", "변경 사항 작성 중", "테스트 실행 중", "검토 준비 완료"],
		waiting: "작업 대기 중",
		working: "작업 중…",
		worktree: "전용 worktree",
	},
	pillarsTitle: "처음부터 끝까지, 온전히 내 것.",
	pillarsBody: "내 에이전트, 내 구독, 내 코드. Zuse는 이 모두를 정돈해 주는 오픈 소스 레이어입니다.",
	star: "GitHub에서 스타 주기",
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
	finalTitle: "지금 바로 에이전트를 실행하세요.",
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
