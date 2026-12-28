import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { isPhone } from "./infra/platform";

// スマホだけの見た目（phone.css）は、この印で分ける。Windows の窓を細くしても変わらない
document.documentElement.classList.toggle("phone", isPhone);

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>
);
