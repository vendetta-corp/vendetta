// Loaded into the mock: its clock runs CAPTURE_SHIFT ms from the computer's (lib.ts).
export const shifted = (ms: number) => {
  const Real = Date;
  globalThis.Date = new Proxy(Real, {
    construct: (_, args) => (args.length ? new (Real as any)(...args) : new Real(Real.now() + ms)),
    apply: () => new Real(Real.now() + ms).toString(),
    get: (date, key) => (key === "now" ? () => Real.now() + ms : Reflect.get(date, key)),
  });
};
if (typeof process !== "undefined" && process.env.CAPTURE_SHIFT) shifted(Number(process.env.CAPTURE_SHIFT));
