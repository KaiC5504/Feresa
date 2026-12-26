/** What the lists hide by more than CSS can say, as the engine gives it. */
export type Special = { selector: { type: string; arg: string }[]; action?: { type: "remove" | "style" | "remove-attr" | "remove-class"; arg?: string } };

/** Sent into the page as text, so all it uses is inside. It goes on as the page changes. */
export function hideSpecial(rules: Special[]) {
  type Test = (text: string) => boolean;
  const reads = (written: string): Test => {
    const [, source, flags] = /^\/(.+)\/([a-z]*)$/s.exec(written) ?? [];
    if (source === undefined) return (text) => text.includes(written);
    const pattern = new RegExp(source, flags!.replace(/[gy]/g, ""));
    return (text) => pattern.test(text);
  };
  const whole = (written: string): Test => (/^\/.+\/[a-z]*$/s.test(written) ? reads(written) : (text) => text === written);
  const unquoted = (text: string) => text.trim().replace(/^(["'])(.*)\1$/s, "$2");

  type Step = (from: Node[]) => Node[];
  const those = (test: (one: Element) => boolean): Step => (from) => from.filter((one) => one instanceof Element && test(one));
  const step = (type: string, arg: string): Step => {
    switch (type) {
      case "css-selector": {
        // What comes before a step such as `main :has-text(x)` ends in the space, and means anything in there.
        const selector = (/[\s>+~]$/.test(arg) ? `${arg}*` : arg).trim();
        return (from) =>
          from.flatMap((one) => {
            if (one instanceof Document) return [...one.querySelectorAll(selector)];
            if (!(one instanceof Element)) return [];
            if (/^[+~]/.test(selector)) {
              const at = [...(one.parentElement?.children ?? [])].indexOf(one) + 1;
              return at === 0 ? [] : [...one.parentElement!.querySelectorAll(`:scope > :nth-child(${at}) ${selector}`)];
            }
            if (/^[\s>]/.test(arg)) return [...one.querySelectorAll(`:scope ${selector}`)];
            return one.matches(selector) ? [one] : [];
          });
      }
      case "has-text": {
        const test = reads(unquoted(arg));
        return those((one) => test(one.textContent ?? ""));
      }
      case "min-text-length":
        return those((one) => (one.textContent ?? "").length >= Number(arg));
      case "matches-path": {
        const test = reads(unquoted(arg));
        return (from) => (test(location.pathname + location.search) ? from : []);
      }
      case "matches-attr": {
        const [, name, value] = /^("[^"]*"|\/.+?\/[a-z]*|[^=]*)(?:=(.*))?$/s.exec(arg.trim()) ?? [];
        const [isName, isValue] = [whole(unquoted(name ?? "")), value === undefined ? () => true : whole(unquoted(value))];
        return those((one) => [...one.attributes].some((its) => isName(its.name) && isValue(its.value)));
      }
      case "matches-css":
      case "matches-css-before":
      case "matches-css-after": {
        const at = arg.indexOf(":");
        const [name, test] = [arg.slice(0, at).trim(), whole(arg.slice(at + 1).trim())];
        const part = type === "matches-css" ? undefined : type.replace("matches-css-", "::");
        return those((one) => test(getComputedStyle(one, part).getPropertyValue(name)));
      }
      case "upward": {
        const levels = Number(arg);
        if (!Number.isInteger(levels)) return (from) => from.flatMap((one) => one.parentElement?.closest(unquoted(arg)) ?? []);
        return (from) =>
          from.flatMap((one) => {
            let above: Node | null = one;
            for (let level = 0; level < levels; level++) above = above?.parentElement ?? null;
            return above ?? [];
          });
      }
      case "xpath":
        return (from) =>
          from.flatMap((one) => {
            const found = document.evaluate(unquoted(arg), one, null, XPathResult.ORDERED_NODE_SNAPSHOT_TYPE);
            return Array.from({ length: found.snapshotLength }, (_, at) => found.snapshotItem(at)!);
          });
      default:
        throw new Error(`no ${type}`);
    }
  };

  const FROM_THE_PAGE = new Set(["css-selector", "matches-path", "xpath"]);
  let known = rules.flatMap(({ selector, action }) => {
    try {
      const steps = selector.map(({ type, arg }) => step(type, arg));
      if (!FROM_THE_PAGE.has(selector[0]!.type)) steps.unshift(step("css-selector", "*"));
      // Hidden it measures otherwise, and would show again.
      return { steps, action, stays: selector.some(({ type }) => type.startsWith("matches-css")) };
    } catch {
      return [];
    }
  });

  /** What was hidden, with the style it had: a page may use an element again for something else. */
  const hidden = new Map<HTMLElement, [value: string, priority: string]>();
  const stay = new Set<HTMLElement>();
  const look = () => {
    const hide = new Set<HTMLElement>();
    known = known.filter(({ steps, action, stays }) => {
      let found: Node[] = [document];
      try {
        for (const step of steps) found = found.length === 0 ? found : [...new Set(step(found))];
      } catch {
        return false;
      }
      for (const one of found) {
        if (!(one instanceof HTMLElement || one instanceof SVGElement) || one === document.documentElement) continue;
        if (action === undefined) (stays ? stay : hide).add(one as HTMLElement);
        else if (action.type === "remove") one.remove();
        else if (action.type === "remove-attr") for (const name of [...one.getAttributeNames()].filter(whole(action.arg ?? ""))) one.removeAttribute(name);
        else if (action.type === "remove-class") for (const name of [...one.classList].filter(whole(action.arg ?? ""))) one.classList.remove(name);
        else
          for (const part of (action.arg ?? "").split(";")) {
            const [name, value] = [part.slice(0, part.indexOf(":")).trim(), part.slice(part.indexOf(":") + 1).replace(/!\s*important\s*$/, "").trim()];
            if (name !== "" && one.style.getPropertyPriority(name) !== "important") one.style.setProperty(name, value, "important");
          }
      }
      return true;
    });
    for (const one of [...hide, ...stay]) {
      if (one.style.getPropertyValue("display") === "none" && one.style.getPropertyPriority("display") === "important") continue;
      hidden.set(one, [one.style.getPropertyValue("display"), one.style.getPropertyPriority("display")]);
      one.style.setProperty("display", "none", "important");
    }
    for (const [one, [value, priority]] of hidden) {
      if (hide.has(one) || stay.has(one)) continue;
      hidden.delete(one);
      one.style.setProperty("display", value, priority);
    }
  };

  let waits = false;
  // A large page that changes all the time gets at most a tenth of its time taken.
  let every = 100;
  const lookSoon = () => {
    if (waits || known.length === 0) return;
    waits = true;
    setTimeout(() => {
      waits = false;
      const from = performance.now();
      look();
      every = Math.max(100, (performance.now() - from) * 10);
    }, every);
  };
  new MutationObserver(lookSoon).observe(document, { childList: true, subtree: true, characterData: true, attributes: true, attributeFilter: ["class", "id"] });
  look();
}
