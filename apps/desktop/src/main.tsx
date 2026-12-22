import { getCurrentWindow } from "@tauri-apps/api/window";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { isWindows } from "./components/layout";
import { SettingsWindow } from "./components/SettingsWindow";
import "./index.css";

const root = document.getElementById("root");
if (!root) throw new Error("Missing #root element");

document.documentElement.classList.toggle("windows", isWindows);

createRoot(root).render(
  <StrictMode>{getCurrentWindow().label === "settings" ? <SettingsWindow /> : <App />}</StrictMode>,
);
