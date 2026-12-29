/** What a page or its loading has to say, over the page. */
export type PageBox = {
  id: number;
  kind: "alert" | "confirm" | "prompt" | "leave" | "sign_in" | "failed";
  title: string;
  text: string;
  yes: string;
  no?: string;
  /** What its field holds at first. */
  value?: string;
};
export type BoxAnswer = { accept: boolean; user?: string; password?: string; text?: string };

function made<K extends keyof HTMLElementTagNameMap>(tag: K, name: string, text = ""): HTMLElementTagNameMap[K] {
  const element = document.createElement(tag);
  element.className = name;
  // Only ever as text: the words can be the page's.
  element.textContent = text;
  return element;
}

/** Draws it in `parent`, in place of the one before. */
export function drawBox(parent: HTMLElement, box: PageBox | null, answer: (answer: BoxAnswer) => void) {
  parent.querySelector(".page-box-over")?.remove();
  if (box === null) return;
  const over = made("div", `page-box-over is-${box.kind}`);
  const form = made("form", "dialog page-box");
  form.setAttribute("role", "alertdialog");
  const title = made("h2", "dialog-title page-box-title", box.title);
  title.id = `page-box-${box.id}`;
  form.setAttribute("aria-labelledby", title.id);
  form.append(title);
  if (box.text !== "") form.append(made("p", "page-box-text", box.text));
  const field = (label: string, type: string) => {
    const input = made("input", "page-box-input");
    input.type = type;
    input.setAttribute("aria-label", label);
    input.placeholder = label;
    input.autocomplete = "off";
    form.append(input);
    return input;
  };
  const fields = box.kind === "sign_in" ? { user: field("User name", "text"), password: field("Password", "password") } : undefined;
  const text = box.kind === "prompt" ? field(box.text || box.title, "text") : undefined;
  if (text !== undefined) {
    text.value = box.value ?? "";
    text.placeholder = "";
  }
  const actions = made("div", "dialog-actions");
  if (box.no !== undefined) {
    const no = made("button", "btn btn-tone btn-md", box.no);
    no.type = "button";
    no.addEventListener("click", () => answer({ accept: false }));
    actions.append(no);
  }
  const yes = made("button", "btn btn-primary btn-md", box.yes);
  yes.type = "submit";
  actions.append(yes);
  form.append(actions);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    answer({ accept: true, ...(fields === undefined ? {} : { user: fields.user.value, password: fields.password.value }), ...(text === undefined ? {} : { text: text.value }) });
  });
  form.addEventListener("keydown", (event) => {
    if (event.key !== "Escape" || box.kind === "failed") return;
    event.stopPropagation();
    answer({ accept: false });
  });
  over.append(form);
  parent.append(over);
  if (parent.classList.contains("is-front") && box.kind !== "failed") (fields?.user ?? text ?? yes).focus();
  text?.select();
}
