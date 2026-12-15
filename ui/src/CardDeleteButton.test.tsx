/** @vitest-environment jsdom */
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { CardDeleteButton } from "./CardDeleteButton";

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});
const button = () => screen.getByRole("button");

it("needs a second, separate click to delete", () => {
  const onDelete = vi.fn();
  render(<CardDeleteButton name="Gate" onDelete={onDelete} />);
  expect(button().getAttribute("aria-label")).toBe("Delete Gate");
  fireEvent.click(button());
  fireEvent.click(button()); // the second half of an accidental double-click
  expect(onDelete).not.toHaveBeenCalled();
  expect(button().getAttribute("aria-label")).toBe("Click again to delete Gate");
  act(() => void vi.advanceTimersByTime(600));
  fireEvent.click(button());
  expect(onDelete).toHaveBeenCalledTimes(1);
});

it.each([
  ["waiting", () => act(() => void vi.advanceTimersByTime(3100))],
  ["Escape", () => fireEvent.keyDown(button(), { key: "Escape" })],
  ["leaving the button", () => fireEvent.pointerLeave(button())],
  ["moving focus", () => fireEvent.blur(button())],
])("%s cancels", (_name, cancel) => {
  const onDelete = vi.fn();
  render(<CardDeleteButton name="Gate" onDelete={onDelete} />);
  fireEvent.click(button());
  cancel();
  expect(button().getAttribute("aria-label")).toBe("Delete Gate");
  act(() => void vi.advanceTimersByTime(600));
  fireEvent.click(button());
  expect(onDelete).not.toHaveBeenCalled();
});
