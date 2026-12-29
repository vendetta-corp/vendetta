import { act, fireEvent, render, screen } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { cardOf, terminalApproval } from "../kit/approval";
import type { Message, Topic } from "../kit/models";
import { ApprovalCard } from "./ApprovalCard";
import { TerminalAnswer } from "./chat/MessageBox";

test("a subagent's dialog names it and its command, and says where to answer", () => {
  const card = cardOf({ tool: "Bash", code: "mkdir -p exp", agent: "Adversarial review", terminal: true })!;
  render(<ApprovalCard card={card} message={{ buttons: [] } as unknown as Message} buttons={false} />);
  expect(screen.getByTestId("approval-agent")).toHaveTextContent("Subagent: Adversarial review");
  expect(screen.getByTestId("approval-code")).toHaveTextContent("mkdir -p exp");
  expect(screen.getByTestId("answerable-note")).toHaveTextContent("Answer it in the agent's terminal. Messages you send wait until its call is done.");
  expect(screen.queryByRole("button", { name: "Allow once" })).toBeNull();
});

test("the bar over the message box names the call only where no card tells of it", () => {
  // The session's own call, which a subagent's dialog does not ask about.
  const info = { tools: [{ name: "Bash", detail: "cargo test", done: false }] } as unknown as Topic;
  const { rerender } = render(<TerminalAnswer topic="t" info={info} told />);
  expect(screen.getByRole("button", { name: "Open terminal" })).toBeInTheDocument();
  expect(screen.queryByText(/cargo test|Answer it/)).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
  rerender(<TerminalAnswer topic="t" info={info} told={false} />);
  expect(screen.getByRole("alert")).toHaveTextContent(/cargo test.*Messages you send wait/);
});

test("a chat whose agent waits says where to answer from its open cards", () => {
  const card = (approval: object) => ({ approval: { tool: "Bash", ...approval } }) as unknown as Message;
  const says = (...messages: Message[]) => terminalApproval(messages, (m) => !m.approval?.terminal);
  expect(says()).toBe("untold");
  expect(says(card({ decision: "allowed" }), card({ terminal: true, decision: "closed" }))).toBe("untold");
  expect(says(card({ terminal: true }))).toBe("told");
  expect(says(card({}))).toBeUndefined();
});

test("Always allow confirmation drops when the card's rule or answerability changes and never auto-reopens", () => {
  vi.useFakeTimers();
  try {
    const buttons = [[{ text: "Allow once", data: "a:1:allow" }, { text: "Deny", data: "a:1:deny", role: "cancel" as const }]];
    const approval = { tool: "Bash", code: "cargo test" };
    const first = { says: "Bash(cargo test) in this project", data: "a:1:always" };
    const second = { says: "Bash(*) everywhere", data: "a:2:always" };
    const message = { id: "m1", topic: "t1", buttons, approval, always: first } as unknown as Message;
    const { rerender } = render(<ApprovalCard card={cardOf(approval, first, false)!} message={message} buttons />);
    act(() => {
      vi.advanceTimersByTime(1000);
    });

    fireEvent.click(screen.getByRole("button", { name: "Always allow" }));
    expect(screen.getByRole("dialog")).toHaveTextContent(first.says);

    // Rule changes on the same message id: dialog closes rather than confirming the new rule.
    const changed = { ...message, always: second } as unknown as Message;
    rerender(<ApprovalCard card={cardOf(approval, second, false)!} message={changed} buttons />);
    expect(screen.queryByRole("dialog")).toBeNull();

    // Open again, then card briefly loses buttons and regains them: never auto-reopens.
    fireEvent.click(screen.getByRole("button", { name: "Always allow" }));
    expect(screen.getByRole("dialog")).toHaveTextContent(second.says);
    rerender(<ApprovalCard card={cardOf(approval, second, false)!} message={changed} buttons={false} />);
    expect(screen.queryByRole("dialog")).toBeNull();
    rerender(<ApprovalCard card={cardOf(approval, second, false)!} message={changed} buttons />);
    expect(screen.queryByRole("dialog")).toBeNull();
  } finally {
    vi.useRealTimers();
  }
});
