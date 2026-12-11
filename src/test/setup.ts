import { afterEach } from "vitest";
import { cleanup } from "@testing-library/react";

// Vitest doesn't expose `afterEach` as a global here, so Testing Library can't
// register its own cleanup: unmount whatever a test rendered before the next.
afterEach(cleanup);
