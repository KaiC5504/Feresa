import { createSignal } from "solid-js";
import { keptDatabase } from "../chat/database";

const STILLS = "stills";
const ICONS = "icons";
const MOST_STILLS = 12;
const MOST_ICONS = 100;

type Kept = { key: string; image: string; at: number };

const database = keptDatabase("feresa-browser", 1, [STILLS, ICONS], { keyPath: "key" });

/** The newest `most` images by key, read from the database when the first one is asked for. */
function keptImages(name: string, most: number) {
  const [images, setImages] = createSignal<ReadonlyMap<string, Kept>>(new Map());
  let loading: Promise<void> | undefined;
  const load = () =>
    (loading ??= database.read<Kept[]>(name, (store) => store.getAll()).then((request) => {
      setImages(new Map(request?.result.map((kept) => [kept.key, kept])));
    }));

  async function drop(gone: (kept: Kept) => boolean) {
    await load();
    const keys = [...images().values()].filter(gone).map((kept) => kept.key);
    if (keys.length === 0) return;
    setImages((all) => new Map([...all].filter(([key]) => !keys.includes(key))));
    await database.change(name, (store) => keys.forEach((key) => store.delete(key)));
  }

  return {
    of(key: string): string | undefined {
      void load();
      return images().get(key)?.image;
    },
    async keep(key: string, image: string) {
      await load();
      const kept: Kept = { key, image, at: Date.now() };
      setImages((all) => new Map(all).set(key, kept));
      await database.change(name, (store) => store.put(kept));
      const oldest = [...images().values()].sort((a, b) => b.at - a.at).slice(most);
      if (oldest.length > 0) await drop((other) => oldest.includes(other));
    },
    forget: (gone: (key: string) => boolean) => drop((kept) => gone(kept.key)),
  };
}

/** Pictures of the owner's own pages by address, and sites' icons by origin, in the interface's own database. */
export function createPictures() {
  return { stills: keptImages(STILLS, MOST_STILLS), icons: keptImages(ICONS, MOST_ICONS) };
}

export type Pictures = ReturnType<typeof createPictures>;
