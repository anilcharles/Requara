import "./storage"; // first: before anything reads localStorage
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { BrowserRouter, Navigate, Route, Routes } from "react-router-dom";
import Apis from "./pages/Apis";
import Design from "./pages/design/Design";
import Docs from "./pages/design/Docs";
import Environments from "./pages/Environments";
import CollectionSettings from "./pages/CollectionSettings";
import History from "./pages/History";
import Monitors from "./pages/Monitors";
import Runner from "./pages/Runner";
import Mocks from "./pages/Mocks";
import Requests from "./pages/requests/Requests";
import Settings from "./pages/Settings";
import Admin from "./pages/admin/Admin";
import SignIn from "./pages/SignIn";
import SignInEmail from "./pages/SignInEmail";
import { onSendNotSaved, onWorkspaceNotKept } from "./personal/backend";
import { AppLayout, PageLayout, WorkspaceLayout } from "./shell/Layouts";
import { PrefsProvider } from "./shell/session";
import { TooltipProvider } from "./ui";
import { message } from "./ui/kit";
import "@fontsource-variable/plus-jakarta-sans";
import "@fontsource-variable/jetbrains-mono";
import "./styles.css";

onSendNotSaved((text) => message.error(text));
onWorkspaceNotKept(() => message.warning("This browser blocks storage for Requara, so My workspace is lost when you close the page. Allow cookies and site data to keep it.", 10));

const queryClient = new QueryClient({ defaultOptions: { queries: { refetchOnWindowFocus: false, retry: 1 } } });

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>
      <BrowserRouter>
        <PrefsProvider>
          <TooltipProvider>
          <Routes>
            <Route path="/signin" element={<SignIn />} />
            <Route path="/signin/email" element={<SignInEmail />} />
            <Route element={<AppLayout />}>
              <Route index element={<Navigate to="/apis" replace />} />
              <Route path="/apis" element={<Apis />} />
              <Route path="/design/:id?" element={<Design />} />
              <Route path="/docs/:id?" element={<Docs />} />
              <Route path="/requests/:id?" element={<Requests />} />
              {/* Rail sections with their own list fill the page; collection pages keep the tree. */}
              <Route element={<PageLayout />}>
                <Route path="/history" element={<History />} />
                <Route path="/mocks" element={<Mocks />} />
                <Route path="/environments/:envId?" element={<Environments />} />
                <Route path="/monitors" element={<Monitors />} />
              </Route>
              <Route element={<WorkspaceLayout />}>
                <Route path="/collections/:id" element={<CollectionSettings />} />
                <Route path="/runner/:id" element={<Runner />} />
              </Route>
              <Route path="/settings/:section?" element={<Settings />} />
              <Route path="/admin/:section?" element={<Admin />} />
              <Route path="*" element={<Navigate to="/apis" replace />} />
            </Route>
          </Routes>
          </TooltipProvider>
        </PrefsProvider>
      </BrowserRouter>
    </QueryClientProvider>
  </StrictMode>,
);
