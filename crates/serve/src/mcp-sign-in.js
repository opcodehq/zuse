const token = location.hash.startsWith("#token=")
	? location.hash.slice(7)
	: null;
if (token) {
	history.replaceState(null, "", location.pathname + location.search);
	fetch("/api/session", {
		method: "POST",
		headers: { "Content-Type": "application/json" },
		body: JSON.stringify({ token }),
	})
		.then((response) => {
			if (response.ok) location.reload();
			else
				(
					document.getElementById("sign-in-status") || document.body
				).textContent =
					"Sign-in expired. Open Manage connections from Zuse again.";
		})
		.catch(() => {
			(document.getElementById("sign-in-status") || document.body).textContent =
				"Could not sign in. Open Manage connections from Zuse again.";
		});
}
