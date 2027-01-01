import { type Context, createContext, useContext } from "solid-js";
import type { CategoryId } from "./Settings";

/** Opens the settings of this device at one of their categories. */
export type OpenSettings = (category: CategoryId) => void;

export const SettingsContext: Context<OpenSettings> = createContext<OpenSettings>(() => {});

export const useSettings = (): OpenSettings => useContext(SettingsContext);
