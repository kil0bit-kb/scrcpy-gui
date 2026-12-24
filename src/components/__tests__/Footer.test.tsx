import { render, screen } from "@testing-library/react";
import { describe, it, expect } from "vitest";
import Footer from "../Footer";

describe("Footer", () => {
    it("gives the four tech attributions identical classes and no divider lines", () => {
        render(<Footer version="1.0.0" />);
        const items = ["scrcpy", "Tauri", "React", "Lucide"].map(
            (name) => screen.getByRole("link", { name }).parentElement!,
        );
        expect(new Set(items.map((i) => i.className)).size).toBe(1);
        expect(items[0].parentElement!.children).toHaveLength(4);
        for (const el of [items[0].parentElement!, ...items]) expect(el.className).not.toMatch(/divide-|border-/);
    });
});
