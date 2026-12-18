import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import "./styles/tokens.css";
import "./styles/global.css";
import "./styles/app.css";
import { EditorMainWindow } from "./windows/EditorMainWindow";
import { RecorderIslandWindow } from "./windows/RecorderIslandWindow";
import { RegionSelectorWindow } from "./windows/RegionSelectorWindow";

const label = getCurrentWebviewWindow().label;

const RootComponent =
  label === "recorder-island"
    ? RecorderIslandWindow
    : label === "region-selector"
      ? RegionSelectorWindow
      : EditorMainWindow;

const container = document.getElementById("root");
if (container) {
  createRoot(container).render(
    <StrictMode>
      <RootComponent />
    </StrictMode>,
  );
}
