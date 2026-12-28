/** Whether each part of the one is the other's too. */
export const isSame = <T extends object>(a: T, b: T) => (Object.keys({ ...a, ...b }) as (keyof T)[]).every((name) => a[name] === b[name]);
