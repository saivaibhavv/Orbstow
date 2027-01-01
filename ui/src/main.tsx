import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { MotionStyle } from "@/knowns/lib/motion";
import { ToastProvider } from "@/knowns/ui/toast";
import { App, Rescue } from "./app";
import { TrayPanel } from "./panel";
import { ShareWindow } from "./share-window";
import { ConfirmProvider } from "./components/common";
import "./index.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <MotionStyle />
    <ToastProvider>
      <ConfirmProvider>
        <Rescue>
          {location.hash === "#panel" ? <TrayPanel /> : location.hash === "#share" ? <ShareWindow /> : <App />}
        </Rescue>
      </ConfirmProvider>
    </ToastProvider>
  </StrictMode>,
);
