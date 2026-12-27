import { expect, it } from "vitest";
import { serverLink } from "./serverLink";

it("reads which server a link is about and what it opens there, and never keeps the code in either", () => {
  const link = (route: string) => serverLink(`#/at/desk.example:8743${route}`);
  const server = { host: "desk.example:8743", url: "wss://desk.example:8743/v1" };
  expect(link("/view/build%20box~plan")).toEqual({ ...server, hash: "#/view/build%20box~plan", at: "#/at/desk.example:8743/view/build%20box~plan" });
  expect(link("/pair/ABCDE-FGHJK")).toEqual({ ...server, hash: "#/", at: "#/at/desk.example:8743/", code: "ABCDE-FGHJK" });
  for (const home of ["", "/", "/pair/", "/pair"]) expect(link(home)).toEqual({ ...server, hash: "#/", at: "#/at/desk.example:8743/" });
  expect(serverLink("#/at/Desk.example:443/")?.host).toBe("desk.example");
  expect(serverLink("#/at/127.0.0.1:8743/view/plan")?.url).toBe("ws://127.0.0.1:8743/v1");
  expect(serverLink("#/at/127.0.0.1.example/")?.url).toBe("wss://127.0.0.1.example/v1");
});

it("takes nothing else for a server", () => {
  for (const hash of ["", "#/", "#/at/", "#/at//view/x", "#/view/at/x", "#/at/me@evil.example/", "#/at/a b/", "#/at/desk.example:x/", "#/at/desk.example/view/%ZZ"]) expect(serverLink(hash), hash).toBeUndefined();
});
