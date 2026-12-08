import {
  Component,
  lazy,
  Suspense,
  type ComponentProps,
  type ErrorInfo,
  type ReactNode
} from "react";

/**
 * The terminal, loaded when it is first mounted.
 *
 * The workspace is the page's one consumer of xterm (the renderer, fit and search addons are ~375 kB
 * of the JS), and most console visits never open a terminal. Keeping the import behind `lazy` means
 * the workspace module is only fetched when a machine with a grant mounts it, instead of with the
 * login page. The workspace itself is unchanged: this file is the boundary, not a second terminal.
 */
const TerminalWorkspace = lazy(() =>
  import("./TerminalWorkspace").then((module) => ({ default: module.TerminalWorkspace }))
);

type TerminalWorkspaceProps = ComponentProps<typeof TerminalWorkspace>;

export function TerminalLoading() {
  return (
    <p className="hint terminal-module-state" role="status">
      Loading the terminal…
    </p>
  );
}

type BoundaryState = { error: Error | null };

/**
 * The error half of the lazy boundary: a module that never arrives must say so in the panel, not
 * leave the operator with an empty terminal and no sentence. The reload is the same recovery the
 * page's root boundary offers, because a failed import is cached by React and cannot be retried by
 * re-rendering the same lazy component.
 */
export class TerminalModuleBoundary extends Component<{ children: ReactNode }, BoundaryState> {
  state: BoundaryState = { error: null };

  static getDerivedStateFromError(error: Error): BoundaryState {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("the terminal module failed to load", error, info.componentStack);
  }

  render() {
    if (this.state.error) {
      return (
        <div className="terminal-module-state" role="alert">
          <p>The terminal could not be loaded. The rest of the console still works.</p>
          <details>
            <summary>Technical detail</summary>
            <p className="mono">{this.state.error.message}</p>
          </details>
          <button className="primary" type="button" onClick={() => window.location.reload()}>
            Reload
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}

export function TerminalWorkspaceLazy(props: TerminalWorkspaceProps) {
  return (
    <TerminalModuleBoundary>
      <Suspense fallback={<TerminalLoading />}>
        <TerminalWorkspace {...props} />
      </Suspense>
    </TerminalModuleBoundary>
  );
}
