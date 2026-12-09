import { BrowserRouter, Routes, Route, useParams } from "react-router-dom";
import { AppLayout } from "./layouts/AppLayout";
import { Welcome } from "./pages/Welcome";
import { ConnectionDetails } from "./pages/connection/details/ConnectionDetails";
import { ConnectionsProvider } from "./context/ConnectionsContext";
import { ToastProvider } from "./context/ToastContext";
import {
  ConnectionActionsProvider,
  useConnectionActions,
} from "./context/ConnectionActionsContext";
import { WorkspaceLeaveProvider } from "./context/WorkspaceLeaveContext";

/**
 * One workspace per connection. Keying on the id means switching connections
 * starts fresh instead of carrying the previous connection's tabs (and the
 * queries they run) across; keying on the epoch means saving new settings for
 * the open connection reconnects with them.
 */
function ConnectionRoute() {
  const { id } = useParams();
  const { connectionEpoch } = useConnectionActions();
  return <ConnectionDetails key={`${id}:${connectionEpoch(id!)}`} />;
}

function App() {
  return (
    <ToastProvider>
      <ConnectionsProvider>
        <BrowserRouter>
          <WorkspaceLeaveProvider>
            <ConnectionActionsProvider>
              <Routes>
                <Route element={<AppLayout />}>
                  <Route path="/" element={<Welcome />} />
                  <Route path="/connection/:id" element={<ConnectionRoute />} />
                </Route>
              </Routes>
            </ConnectionActionsProvider>
          </WorkspaceLeaveProvider>
        </BrowserRouter>
      </ConnectionsProvider>
    </ToastProvider>
  );
}

export default App;
