// Where each Intern's Drive is open: the folder on show, kept while the panel changes pages.
import { createStore } from "solid-js";

const [places, setPlaces] = createStore<Record<string, string>>({});
/** The open folder, or "" for the front of Drive. */
export const folderOf = (id: string) => places[id] ?? "";
export const openFolder = (id: string, path: string) => setPlaces((draft) => { draft[id] = path; });
