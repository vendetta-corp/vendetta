// A part of the page that fails to draw shows a note in its place, never a blank page,
// and draws again once the chat state changes or on Try again.
import { Component, type ReactNode } from "react";
import { useApp } from "../model/store";
import { Button, Empty } from "./common";

/** A test sets `VENDETTA_TEST.RENDER_ERROR` to a part's name to make it fail to draw. */
function TestThrow({ part }: { part: string }) {
  if ((globalThis as { VENDETTA_TEST?: Record<string, unknown> }).VENDETTA_TEST?.RENDER_ERROR === part) throw new Error(`Test render error in ${part}`);
  return null;
}

type Props = { part: string; reset: unknown; children: ReactNode };

class Boundary extends Component<Props, { failed: boolean; at: unknown }> {
  state = { failed: false, at: undefined as unknown };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  static getDerivedStateFromProps(props: Props, state: { failed: boolean; at: unknown }) {
    if (state.failed && props.reset !== state.at) return { failed: false, at: props.reset };
    return state.failed ? null : { at: props.reset };
  }

  componentDidCatch(error: unknown) {
    console.error(`${this.props.part} failed to draw`, error);
  }

  render() {
    if (this.state.failed)
      return (
        <div className="screen screen--empty" role="alert">
          <Empty title="This part didn't load" action={<Button size="sm" onClick={() => this.setState({ failed: false })}>Try again</Button>}>
            It loads again on its own once new data arrives.
          </Empty>
        </div>
      );
    return (
      <>
        <TestThrow part={this.props.part} />
        {this.props.children}
      </>
    );
  }
}

/** Wraps `children` so an error drawing them shows a note in their place; a new chat state draws them again. */
export function Recover({ part, children }: { part: string; children: ReactNode }) {
  const reset = useApp((s) => s.state);
  return (
    <Boundary part={part} reset={reset}>
      {children}
    </Boundary>
  );
}
