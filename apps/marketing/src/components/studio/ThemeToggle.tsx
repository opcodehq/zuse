import { Moon, Sun } from "lucide-react";
import { useEffect, useState } from "react";

/** Switches the site theme the same way the header toggle does: .dark on <html>, saved as "theme". */
export function ThemeToggle({ className }: { className?: string }) {
	const [dark, setDark] = useState(false);
	useEffect(() => setDark(document.documentElement.classList.contains("dark")), []);
	return (
		<button
			type="button"
			aria-label={dark ? "Switch to light theme" : "Switch to dark theme"}
			className={className}
			onClick={() => {
				const next = document.documentElement.classList.toggle("dark");
				localStorage.setItem("theme", next ? "dark" : "light");
				setDark(next);
			}}
		>
			{dark ? <Sun size={14} aria-hidden /> : <Moon size={14} aria-hidden />}
		</button>
	);
}
