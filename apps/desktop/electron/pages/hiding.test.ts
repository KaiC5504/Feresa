import { afterEach, expect, test, vi } from "vitest";
import { hideSpecial, type Special } from "./hiding";

const css = (arg: string) => ({ type: "css-selector", arg });
const step = (type: string, arg: string) => ({ type, arg });

function page(html: string, ...rules: Special[]) {
  document.body.innerHTML = html;
  hideSpecial(rules);
}
const isHidden = (id: string) => document.getElementById(id)!.style.getPropertyValue("display") === "none";

afterEach(() => {
  document.body.innerHTML = "";
});

test("the box around a word is hidden and the one beside it stays", () => {
  page(
    `<div id=a><p><b class=tag>Sponsored</b></p></div><div id=b><p><b class=tag>News</b></p></div>`,
    { selector: [css(".tag"), step("has-text", "/^spons/i"), step("upward", "2")] },
  );
  expect([isHidden("a"), isHidden("b")]).toEqual([true, false]);
});

test("each kind of step finds what it says", () => {
  const html = `<section class=box id=s><i id=short>Ad</i><i id=long data-kind="ad-1">Advertisement</i></section><p id=next>Next</p>`;
  const finds = (id: string, ...selector: Special["selector"]) => {
    page(html, { selector });
    expect(isHidden(id), JSON.stringify(selector)).toBe(true);
  };
  finds("long", css("i"), step("min-text-length", "5"));
  finds("long", css("i"), step("matches-attr", `"data-kind"="/^ad-/"`));
  finds("s", css("#short"), step("upward", ".box"));
  finds("short", css(".box"), step("has-text", "Ad"), css(" > i"));
  finds("next", css("#long"), step("upward", "1"), css(" + p"));
  finds("next", step("xpath", "//p"));
  finds("next", step("matches-path", "/"), css(" p"));
  finds("next", css("p"), step("matches-css", "display: block"));
  page(html, { selector: [step("matches-path", "/elsewhere"), css(" p")] });
  expect(isHidden("next")).toBe(false);
});

test("a rule can take away an element, a class or an attribute, or give a style", () => {
  page(
    `<div id=a class="ad big"></div><div id=b class="lock on"></div><div id=c onclick="x()"></div><div id=d></div>`,
    { selector: [css("#a")], action: { type: "remove" } },
    { selector: [css("#b")], action: { type: "remove-class", arg: "lock" } },
    { selector: [css("#c")], action: { type: "remove-attr", arg: "/^on/" } },
    { selector: [css("div"), step("matches-attr", "id=d")], action: { type: "style", arg: "height: 5px !important; color: red" } },
  );
  expect(document.getElementById("a")).toBeNull();
  expect(document.getElementById("b")!.className).toBe("on");
  expect(document.getElementById("c")!.hasAttribute("onclick")).toBe(false);
  expect(document.getElementById("d")!.style.height).toBe("5px");
});

test("what comes later is hidden, and an element used again for news shows as before", async () => {
  page(`<ul id=list></ul>`, { selector: [css("li"), step("has-text", "Sponsored")] });
  document.getElementById("list")!.innerHTML = `<li id=one style="display: flex">Sponsored</li>`;
  await vi.waitFor(() => expect(isHidden("one")).toBe(true));
  document.getElementById("one")!.textContent = "News";
  await vi.waitFor(() => expect(document.getElementById("one")!.style.display).toBe("flex"));
});

test("a step after a space is for what is inside", () => {
  page(`<main id=m><p id=a>Sponsored</p><p id=b>News</p></main>`, { selector: [css("main "), step("has-text", "Sponsored")] });
  expect([isHidden("m"), isHidden("a"), isHidden("b")]).toEqual([false, true, false]);
});

// The rules of the tests before this one still watch the document, so its names are its own.
test("what is hidden by how it looks stays hidden", async () => {
  page(`<p id=looks>Ad</p><ul></ul>`, { selector: [css("p"), step("matches-css", "display: block")] }, { selector: [css("li"), step("has-text", "x")] });
  document.querySelector("ul")!.innerHTML = "<li id=one>x</li>";
  await vi.waitFor(() => expect(isHidden("one")).toBe(true));
  expect(isHidden("looks")).toBe(true);
});

test("a rule that cannot be read leaves the others alone", () => {
  page(`<p id=a>Ad</p>`, { selector: [css("p:no-such(")] }, { selector: [step("new-kind", "x")] }, { selector: [css("p"), step("has-text", "Ad")] });
  expect(isHidden("a")).toBe(true);
});
