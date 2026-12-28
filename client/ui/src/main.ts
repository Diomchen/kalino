// The window starts: in the user's language (for the system to pick its fonts), the app put in the page.
import { mount } from "svelte";
import App from "./App.svelte";
import { lang } from "./host";
import "./app.css";

document.documentElement.lang = lang();
mount(App, { target: document.body });
