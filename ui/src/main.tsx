import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { MotionStyle } from "@/knowns/lib/motion";
import { ToastProvider } from "@/knowns/ui/toast";
import { App, Rescue } from "./app";
import { ConfirmProvider } from "./components/common";
import "./index.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <MotionStyle />
    <ToastProvider>
      <ConfirmProvider>
        <Rescue>
          <App />
        </Rescue>
      </ConfirmProvider>
    </ToastProvider>
  </StrictMode>,
);
