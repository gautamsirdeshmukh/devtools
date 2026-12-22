import { describe, expect, it } from "vitest";
import { DEFAULT_LOOK, lookProperties, parseLook, resolveScheme } from "./colorScheme";
import { TOKEN_NAMES } from "../ui/palettes";

describe("resolveScheme", () => {
  it("follows the system only for auto", () => {
    expect(resolveScheme("auto", "dark")).toBe("dark");
    expect(resolveScheme("auto", "light")).toBe("light");
    expect(resolveScheme("light", "dark")).toBe("light");
    expect(resolveScheme("dark", "light")).toBe("dark");
  });
});

describe("parseLook", () => {
  it("reads nothing, garbage and the wrong shapes as the default look", () => {
    for (const raw of [null, "", "not json", "[]", "42", '{"theme":7}']) expect(parseLook(raw)).toEqual(DEFAULT_LOOK);
  });

  it("keeps valid fields and drops invalid ones", () => {
    const look = parseLook(
      JSON.stringify({ theme: "nord", accent: "#D6336C", interfaceFont: "lato", codeFont: "comic", sizes: { chat: 17.4, code: "big" } }),
    );
    expect(look).toEqual({
      theme: "nord",
      accent: "#d6336c",
      interfaceFont: "lato",
      codeFont: "system",
      sizes: { ...DEFAULT_LOOK.sizes, chat: 17 },
    });
    expect(parseLook('{"theme":"neon","accent":"red"}')).toMatchObject({ theme: "strandly", accent: null });
  });

  it("keeps an installed family the user typed, cleaned for CSS", () => {
    expect(parseLook('{"codeFont":"family:Fira \\"Code\\";"}').codeFont).toBe("family:Fira Code");
  });
});

describe("lookProperties", () => {
  it("sets nothing for the default look, so tokens.css applies as is", () => {
    expect(lookProperties(DEFAULT_LOOK, "light")).toEqual({});
    expect(lookProperties(DEFAULT_LOOK, "dark")).toEqual({});
  });

  it("sets every color token for another theme or an accent", () => {
    for (const look of [{ ...DEFAULT_LOOK, theme: "gruvbox" }, { ...DEFAULT_LOOK, accent: "#3478f6" }]) {
      const props = lookProperties(look, "dark");
      expect(Object.keys(props).sort()).toEqual(TOKEN_NAMES.map((n) => `--ui-${n}`).sort());
    }
  });

  it("sets the fonts and the sizes that differ from the standard", () => {
    const props = lookProperties({ ...DEFAULT_LOOK, interfaceFont: "lato", codeFont: "family:Iosevka", sizes: { ...DEFAULT_LOOK.sizes, chat: 18 } }, "light");
    expect(props["--ui-font"]).toMatch(/^"Lato", -apple-system/);
    expect(props["--ui-mono"]).toMatch(/^"Iosevka", ui-monospace/);
    expect(props["--ui-chat-size"]).toBe("18px");
    expect(props["--ui-chat-scale"]).toBe("1.2");
    expect(props["--ui-code-size"]).toBeUndefined();
  });
});
