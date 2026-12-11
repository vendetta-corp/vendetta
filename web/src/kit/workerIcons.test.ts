import { describe, expect, it } from "vitest";
import { builtInIcon, osName, workerIcon, workerIconTitle, workerIconValid, workerIcons } from "./workers";

describe("a worker's icon", () => {
  it("is the owner's pick, else apple for macOS and linux for any other", () => {
    expect(workerIcon({ os: "macos" })).toBe("apple");
    expect(workerIcon({ os: "linux" })).toBe("linux");
    expect(workerIcon({ os: "freebsd" })).toBe("linux");
    expect(workerIcon(undefined)).toBe("linux");
    expect(workerIcon({ os: "linux", icon: "cloud" })).toBe("cloud");
    expect(workerIcon({ os: "macos", icon: "🦀" })).toBe("🦀");
  });

  it("is one of the built-in set or one emoji", () => {
    expect(workerIcons()).toEqual(["linux", "apple", "desktop", "laptop", "server", "raspberry-pi", "cloud"]);
    for (const icon of workerIcons()) expect(builtInIcon(icon), icon).toBe(true);
    expect(workerIconValid("🦀")).toBe(true);
    expect(workerIconValid("👩🏽‍💻")).toBe(true);
    expect(workerIconValid("🦀 🦀")).toBe(false);
    expect(workerIconValid("rocket")).toBe(false);
    expect(workerIconValid("a")).toBe(false);
    expect(workerIconValid("")).toBe(false);
    expect(builtInIcon("🦀")).toBe(false);
  });

  it("words built-in icons and OSes as people say them", () => {
    expect(workerIconTitle("raspberry-pi")).toBe("Raspberry Pi");
    expect(workerIconTitle("🦀")).toBe("🦀");
    expect(osName("macos")).toBe("macOS");
    expect(osName("linux")).toBe("Linux");
    expect(osName("haiku")).toBe("Haiku");
    expect(osName(undefined)).toBeUndefined();
  });
});
