import { render, screen, fireEvent } from "@testing-library/react";
import { describe, it, expect, vi } from "vitest";
import LogPanel from "../LogPanel";

describe("LogPanel", () => {
    it("uses the shared card surface and is not forced dark", () => {
        const { container } = render(<LogPanel logs={[]} onClear={() => {}} />);
        expect(container.firstChild).toHaveClass("card-surface");
        expect(container.firstChild).not.toHaveClass("force-dark");
    });

    it("runs the trimmed command on Enter and clears the input", () => {
        const onRunCommand = vi.fn();
        render(<LogPanel logs={[]} onClear={() => {}} onRunCommand={onRunCommand} />);
        const input = screen.getByRole("textbox");
        fireEvent.change(input, { target: { value: "  adb devices  " } });
        fireEvent.keyDown(input, { key: "Enter" });
        expect(onRunCommand).toHaveBeenCalledWith("adb devices");
        expect(input).toHaveValue("");
    });

    it("calls onClear from the Clear button", () => {
        const onClear = vi.fn();
        render(<LogPanel logs={["a"]} onClear={onClear} />);
        fireEvent.click(screen.getByRole("button", { name: /clear/i }));
        expect(onClear).toHaveBeenCalledOnce();
    });
});
