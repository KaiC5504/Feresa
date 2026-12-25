import { EventEmitter } from "node:events";
import { describe, expect, it, vi } from "vitest";
import { FromChrome } from "./fromChrome";
import { Life } from "./life";

const { native } = vi.hoisted(() => ({
  native: { fromChromeListen: vi.fn(), fromChromeCookies: vi.fn(() => [{}]), fromChromeDone: vi.fn() },
}));
vi.mock("./native", () => ({ nativeAs: () => native }));
vi.mock("./updates", () => ({ installDir: "C:\\Feresa" }));

/** `comeBack` is the owner's return to Feresa's window. */
function setUp(isFocused: boolean) {
  let copy: (id: number) => void = () => {};
  const window = Object.assign(new EventEmitter(), { isFocused: () => isFocused });
  const told: unknown[] = [];
  const shell = {
    noFocus: false,
    window,
    life: new Life(),
    on: (_: string, handler: typeof copy) => (copy = handler),
    emit: (...what: unknown[]) => told.push(what),
  };
  const signIns = { putIn: async (cookies: () => object[]) => ({ cookies: cookies() }) };
  new FromChrome(shell as never, signIns as never);
  const press = async (id: number, copied: object | null) => {
    native.fromChromeDone.mockReturnValueOnce(copied);
    copy(id);
    await new Promise((done) => setTimeout(done, 0));
  };
  return { press, told, comeBack: () => window.emit("focus") };
}

describe("what came from Chrome", () => {
  it("is_told_once_the_owner_is_back_and_two_copies_as_the_last", async () => {
    const { press, told, comeBack } = setUp(false);
    await press(1, { came: 5, missed: 0 });
    await press(2, { came: 7, missed: 1 });
    expect(native.fromChromeDone).toHaveBeenLastCalledWith(2, { cookies: [{}] });
    expect(told).toEqual([]);
    comeBack();
    expect(told).toEqual([["feresa://browser/copied", { came: 7, missed: 1 }]]);
    comeBack();
    expect(told).toHaveLength(1);
  });

  it("is_told_at_once_in_front_and_not_at_all_when_it_failed", async () => {
    const { press, told } = setUp(true);
    await press(1, null);
    expect(told).toEqual([]);
    await press(2, { came: 1, missed: 0 });
    expect(told).toHaveLength(1);
  });
});
