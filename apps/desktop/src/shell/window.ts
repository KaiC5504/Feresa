import { type Accessor, type Context, createContext, useContext } from "solid-js";

export interface WindowControls {
  minimize(): void;
  toggleMaximize(): void;
  close(): void;
  isMaximized: Accessor<boolean>;
}

const noop = () => {};

export const WindowContext: Context<WindowControls> = createContext<WindowControls>({
  minimize: noop,
  toggleMaximize: noop,
  close: noop,
  isMaximized: () => false,
});

export function useWindow(): WindowControls {
  return useContext(WindowContext);
}
