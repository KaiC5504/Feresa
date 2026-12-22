import { cleanup, render } from "@solidjs/testing-library";
import { afterEach, describe, expect, it } from "vitest";
import { Address, Host, Middle } from "./Entry";
import { plain, shownOrigin } from "./site";

afterEach(cleanup);

/** What always shows of it, after what may be cut. */
const kept = (view: { container: HTMLElement }) => view.container.querySelector(".cut-tail")!.textContent;

describe("text from outside", () => {
  it("a_host_is_cut_only_before_a_dot_and_never_in_its_last_two_names", () => {
    for (const [host, tail] of [
      ["accounts.google.com.evil-site.example", ".evil-site.example"],
      ["secure-login-for-the-customers-of-wellsfargo.com", "secure-login-for-the-customers-of-wellsfargo.com"],
      ["www.secure-login-for-the-customers-of-wellsfargo.com", ".secure-login-for-the-customers-of-wellsfargo.com"],
      ["m.secure-login-for-the-customers.test", "m.secure-login-for-the-customers.test"],
      ["google.com.evil.co.uk", ".com.evil.co.uk"],
      ["localhost:5173", "localhost:5173"],
    ]) {
      const view = render(() => <Host text={host!} />);
      expect(kept(view)).toBe(tail);
      expect(view.container.textContent).toBe(host);
      view.unmount();
    }
  });

  it("a_file_name_keeps_its_end", () => {
    expect(kept(render(() => <Middle text="kite-patterns-full-edition-2026.tar.gz" />))).toBe("on-2026.tar.gz");
  });

  it("an_address_gives_up_its_path_before_its_host", () => {
    const web = render(() => <Address page={{ url: "https://developer.mozilla.org/en-US/docs?q=1", title: "Docs" }} />);
    expect(web.container.querySelector(".address-path")!.textContent).toBe("/en-US/docs?q=1");
    expect(web.container.textContent).toBe("developer.mozilla.org/en-US/docs?q=1");
    web.unmount();
    const untitled = render(() => <Address page={{ url: "https://docs.test/a", title: " " }} />);
    expect(untitled.container.textContent).toBe("/a");
    untitled.unmount();
    expect(kept(render(() => <Address page={{ url: "file:///D:/kites/a%20long%20report%20name.html", title: "" }} />))).toBe("port name.html");
  });

  it("a_site_that_asks_says_when_it_is_not_secure", () => {
    expect(["https://a.test", "http://a.test", "http://127.0.0.1:80", "file://"].map(shownOrigin)).toEqual([
      "a.test",
      "http://a.test",
      "127.0.0.1:80",
      "A local page",
    ]);
  });

  it("marks_nobody_sees_are_left_out", () => {
    expect(plain("pay\u00ADpal\u061C.com")).toBe("paypal.com");
  });
});
