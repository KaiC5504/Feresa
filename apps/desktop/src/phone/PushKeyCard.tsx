import { createEffect, createSignal, createUniqueId, on, Show } from "solid-js";
import { fileName } from "../chat/fileDrop";
import { openLink } from "../chat/links";
import { RpcFailure } from "../client/connection";
import { pick } from "../picker/request";
import { messageOf } from "../state/app";
import { Alert } from "../ui/Alert";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import type { PhoneStore } from "./store";

/** The name Apple gives the file, which says the key's id. */
const NAMED_KEY = /^AuthKey_[A-Z0-9]{10}\.p8$/i;
const APPLE_KEYS = "https://developer.apple.com/account/resources/authkeys/list";
const KEY_ID = /^[A-Z0-9]{10}$/;

/** Apple's push key, which lets this PC notify the phones. */
export function PushKeyCard(props: { store: PhoneStore }) {
  const store = props.store;
  const [saving, setSaving] = createSignal(false);
  const [problem, setProblem] = createSignal<string>();
  const [said, setSaid] = createSignal<string>();
  /** The key chosen last whose file name does not say its id. */
  const [unnamed, setUnnamed] = createSignal<string>();
  const key = () => store.status()?.push_key;
  const phones = () => store.status()?.phones ?? [];
  let change: HTMLButtonElement | undefined;
  let picking = false;
  let testing = false;

  const clear = () => {
    setProblem();
    setSaid();
  };
  // What the last test came to was about the key as it was then.
  createEffect(on(() => `${key()?.file_name} ${key()?.problem}`, clear, { defer: true }));

  async function choose() {
    if (picking || saving()) return;
    picking = true;
    const [path] = await pick("files", { title: "Choose a push key", action: "Choose" });
    picking = false;
    if (path === undefined) return;
    clear();
    setUnnamed();
    if (NAMED_KEY.test(fileName(path))) await save(path);
    else setUnnamed(path);
  }

  async function save(path: string, keyId?: string) {
    setSaving(true);
    setProblem();
    try {
      await store.setPushKey(path, keyId);
      setUnnamed();
    } catch (error) {
      const asksForId = keyId === undefined && error instanceof RpcFailure && error.code === "bad_request" && /key id/i.test(error.message);
      if (asksForId) setUnnamed(path);
      else setProblem(messageOf(error));
    } finally {
      setSaving(false);
      // The field took the focus with it, and its button could not take it back while saving.
      if (keyId !== undefined && unnamed() === undefined) change?.focus();
    }
  }

  async function test() {
    if (testing) return;
    clear();
    if (phones().length === 0) return void setSaid("Add your iPhone first, then send it a test.");
    testing = true;
    setSaid("Sending…");
    try {
      await store.testPush();
      setSaid(`Sent. Your ${phones().length > 1 ? "iPhones show" : "iPhone shows"} it in a moment.`);
    } catch (error) {
      setSaid();
      setProblem(messageOf(error));
    } finally {
      testing = false;
    }
  }

  return (
    <>
      <div class="phone-row phone-key ui-row">
        <Icon name="key" />
        <div class="phone-row-text ui-grow">
          <Show
            when={key()}
            fallback={
              <>
                <span class="phone-warn">Your iPhone gets no notifications until you choose a push key</span>
                <small>It is a file from Apple that lets your devices notify it. You need to do this once.</small>
              </>
            }
          >
            {(known) => (
              <>
                <span class="phone-name">{known().file_name}</span>
                <Show when={known().problem} fallback={<small>Lets this PC notify your iPhone</small>}>
                  {(why) => <small class="phone-refused">{why()}</small>}
                </Show>
              </>
            )}
          </Show>
        </div>
        <div class="phone-row-actions">
          <Show when={key() !== undefined}>
            <Button disabled={store.away() || saving()} onClick={() => void test()}>
              Send a test
            </Button>
          </Show>
          <Button ref={change} kind={key() === undefined ? "tone" : "ghost"} disabled={store.away() || saving()} label={key() === undefined ? undefined : "Change push key"} onClick={() => void choose()}>
            {key() === undefined ? "Choose a key" : "Change"}
          </Button>
        </div>
      </div>
      <Show when={key() === undefined}>
        <KeySteps />
      </Show>
      <Show when={unnamed()} keyed>
        {(path) => (
          <KeyIdField
            file={fileName(path)}
            busy={saving() || store.away()}
            onSave={(keyId) => void save(path, keyId)}
            onCancel={() => {
              setUnnamed();
              setProblem();
              change?.focus();
            }}
          />
        )}
      </Show>
      <Alert class="flow-error phone-note" text={problem() !== key()?.problem && problem()} />
      <div role="status">
        <Show when={said()}>{(text) => <p class="phone-note">{text()}</p>}</Show>
      </div>
    </>
  );
}

function KeySteps() {
  return (
    <ol class="phone-steps" aria-label="How to get a push key">
      <li>
        Sign in to{" "}
        <a
          href={APPLE_KEYS}
          onClick={(event) => {
            event.preventDefault();
            openLink(APPLE_KEYS);
          }}
        >
          developer.apple.com
        </a>{" "}
        and open Certificates, Identifiers & Profiles, then Keys.
      </li>
      <li>Press +, give the key a name and tick Apple Push Notifications service (APNs).</li>
      <li>Press Configure and choose Sandbox & Production, then save, continue and Register.</li>
      <li>Download the .p8 file. Apple gives it only once, so keep it.</li>
      <li>Press Choose a key here and pick that file.</li>
    </ol>
  );
}

function KeyIdField(props: { file: string; busy: boolean; onSave(keyId: string): void; onCancel(): void }) {
  const id = createUniqueId();
  const [wrong, setWrong] = createSignal(false);
  let input!: HTMLInputElement;

  function save() {
    const keyId = input.value.trim().toUpperCase();
    const fits = KEY_ID.test(keyId);
    setWrong(!fits);
    if (!fits) input.focus();
    else if (!props.busy) props.onSave(keyId);
  }

  return (
    <div
      class="phone-key-id"
      onKeyDown={(event) => {
        if (event.key !== "Escape") return;
        event.preventDefault();
        props.onCancel();
      }}
    >
      <label class="dialog-label" for={id}>
        Key ID
      </label>
      <div class="phone-key-line">
        <input
          ref={(field) => {
            input = field;
            queueMicrotask(() => field.focus());
          }}
          id={id}
          class="dialog-input"
          aria-describedby={`${id}-hint`}
          aria-invalid={wrong()}
          autocomplete="off"
          spellcheck={false}
          onInput={() => setWrong(false)}
          onKeyDown={(event) => event.key === "Enter" && !event.isComposing && save()}
        />
        <Button kind="primary" disabled={props.busy} onClick={save}>
          Save
        </Button>
        <Button kind="ghost" onClick={props.onCancel}>
          Cancel
        </Button>
      </div>
      <p id={`${id}-hint`} class="phone-hint" classList={{ "phone-refused": wrong() }}>
        <Show
          when={wrong()}
          fallback={`${props.file} does not say it. Apple shows it beside the key, under Certificates, Identifiers & Profiles, then Keys.`}
        >
          A Key ID is 10 letters or digits.
        </Show>
      </p>
    </div>
  );
}
