const show = (title, text, code) => {
	document.getElementById("title").textContent = title;
	document.getElementById("text").textContent = text;
	const box = document.getElementById("code");
	box.hidden = !code;
	box.textContent = code || "";
};
const ask = async (body) => {
	const response = await fetch(location.pathname.replace(/authorize$/, "ask"), {
		method: "POST",
		headers: { "Content-Type": "application/json" },
		body: JSON.stringify(body),
	});
	if (response.status === 503) throw new Error("offline");
	if (!response.ok) throw new Error("refused");
	return response.json();
};
const pause = (ms) => new Promise((done) => setTimeout(done, ms));
const offline = () =>
	show(
		"Your computer can't be reached",
		"Check that it is awake and Zuse is open, then reload this page.",
	);

(async () => {
	let asked;
	try {
		asked = await ask({
			request: Object.fromEntries(new URLSearchParams(location.search)),
		});
	} catch (error) {
		if (error.message === "offline") return offline();
		return show(
			"This link doesn't work",
			"Start again from the app you want to connect.",
		);
	}
	show(
		`Connect ${asked.name} to Zuse`,
		"Zuse on your computer shows the same code. Choose there what the app may use.",
		asked.code,
	);
	for (;;) {
		await pause(1500);
		let answer;
		try {
			answer = await ask({ waiting: asked.waiting });
		} catch {
			// A short break in the connection; the request waits on the computer.
			continue;
		}
		if (answer.state === "allowed") {
			const target = new URL(answer.redirect);
			if (!["https:", "http:"].includes(target.protocol)) return;
			show("Connected", "You can close this page.");
			return location.replace(target);
		}
		if (answer.state === "denied")
			return show("Not connected", "This was declined in Zuse.");
		if (answer.state === "expired")
			return show(
				"This took too long",
				"Start again from the app you want to connect.",
			);
	}
})();
