(() => {
    const link = document.querySelector(".buttons a");
    const status = document.querySelector(".hint");
    status.setAttribute("role", "status");
    link.addEventListener("click", () => {
        status.textContent = "Waiting for Google. This tab will update automatically.";
        link.firstChild.textContent = "Reopen sign-in";
    });
    async function check() {
        try {
            const response = await fetch("status", {cache: "no-store"});
            if (response.status === 204) {
                setTimeout(check, 1200);
            } else if (response.ok) {
                location.replace("result");
            } else {
                throw new Error();
            }
        } catch {
            link.remove();
            status.textContent = "This sign-in has ended. Return to Zuse to check your account or try again.";
        }
    }
    check();
})();
