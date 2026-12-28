/** @vitest-environment jsdom */
import { afterEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { ConnectionBendSetting } from "./ConnectionBendSetting";
import { readFlowBend, writeFlowBend, type FlowBend } from "./preferences";

afterEach(cleanup);

function storage() {
  const values = new Map<string, string>();
  return {
    values,
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => {
      values.set(key, value);
    },
  };
}

it("stores the bend choice, defaulting to classic for anything unknown", () => {
  const state = storage();
  expect(readFlowBend(state)).toBe("classic");
  for (const bend of ["arc", "elbow", "straight", "classic"] as FlowBend[]) {
    writeFlowBend(state, bend);
    expect(readFlowBend(state)).toBe(bend);
  }
  state.values.set("audiorouter.ui.flow-bend", "zigzag");
  expect(readFlowBend(state)).toBe("classic");
  expect(
    readFlowBend({
      getItem: () => {
        throw new Error("blocked");
      },
    }),
  ).toBe("classic");
  expect(() =>
    writeFlowBend(
      {
        setItem: () => {
          throw new Error("blocked");
        },
      },
      "arc",
    ),
  ).not.toThrow();
  expect(readFlowBend(null)).toBe("classic");
});

it("offers all visual bends and explains the selected one", () => {
  const onChange = vi.fn();
  const view = render(<ConnectionBendSetting bend="classic" onChange={onChange} />);
  const select = screen.getByLabelText("How connections bend") as HTMLSelectElement;
  expect([...select.options].map((option) => option.value)).toEqual(["classic", "arc", "elbow", "straight"]);
  expect([...select.options].map((option) => option.textContent)).toEqual([
    "Classic curve",
    "Gentle arc",
    "Right-angle bends",
    "Straight lines",
  ]);
  fireEvent.change(select, { target: { value: "elbow" } });
  expect(onChange).toHaveBeenCalledWith("elbow");
  view.rerender(<ConnectionBendSetting bend="arc" onChange={onChange} />);
  expect(screen.getByText(/One smooth curve that bows/)).toBeTruthy();
});
