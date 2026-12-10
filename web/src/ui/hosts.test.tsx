// VMs in the web client against the mock's hosts (mock/hosts.ts, in the sharing
// world): New project's Runtime choice, Settings → Fleet → Hosts, New host and
// its job, and a made host's page with its actions (docs/app-protocol.md, "Hosts"). New host's
// name check on this worker alone stays in e2e/hosts.spec.ts for now.
import { expect, test } from "vitest";
import { all, mock, openApp, screen, sentFrames, waitFor, within } from "../test/app";

/** Opens the app with sharing on, after the mock paths in `setup`. */
const open = (route = "#/", setup: string[] = []) =>
  openApp(route, {
    before: async () => {
      await mock("/sharing?on");
      for (const path of setup) await mock(path);
    },
  });

const $ = <T extends HTMLElement = HTMLElement>(selector: string, root: ParentNode = document) => root.querySelector<T>(selector);
const dialogEl = () => all("dialog[open]").at(-1)!;
const dialog = () => within(dialogEl());
const hostsEl = () => screen.getByRole("navigation", { name: "Hosts" });
const texts = (selector: string, root: ParentNode = document) => all(selector, root).map((el) => el.textContent?.trim());
const options = (select: HTMLElement) => [...(select as HTMLSelectElement).options].map((o) => o.textContent);

test("New project offers the runtimes that run here, says why one can't, and sends a VM's changed sizes", async () => {
  const creates = sentFrames(["projects"]);
  const { user } = await open();
  await user.click(within($(".sidebar__head")!).getByRole("button", { name: "More" }));
  await user.click(await screen.findByRole("menuitem", { name: "New project" }));
  const runtime = () => dialog().getByLabelText("Runtime");
  await waitFor(() => expect(options(runtime())).toEqual(["Container", "VM"]));
  expect(runtime()).toHaveValue("podman");
  expect(dialog().getByText(/Micro VM can't run here: no writable \/dev\/kvm\./)).toBeInTheDocument();
  expect($("#sandbox-cpus", dialogEl())).toBeNull();
  await user.selectOptions(runtime(), "vm");
  await waitFor(() => expect($("#sandbox-cpus .stepper__value", dialogEl())).toHaveTextContent(/^2$/));
  expect($("#sandbox-memory .stepper__value", dialogEl())).toHaveTextContent(/^4 GB$/);
  expect($("#sandbox-disk .stepper__value", dialogEl())).toHaveTextContent(/^30 GB$/);
  await waitFor(() => expect(dialog().getByText(/VM: a full VM on this host\./)).toBeInTheDocument());
  await waitFor(() => expect(dialog().getByText(/VM folder: 14 GB of 40 GB used/)).toBeInTheDocument());
  await user.click(dialog().getByRole("button", { name: "More cpus" }));
  await user.click(dialog().getByRole("button", { name: "More disk" }));
  await waitFor(() => expect($("#sandbox-disk .stepper__value", dialogEl())).toHaveTextContent(/^35 GB$/));
  await user.type(dialog().getByLabelText("Project name"), "vmbench");
  await user.click(dialog().getByRole("button", { name: "Create" }));
  await waitFor(() => expect($(".job.is-done", dialogEl())).not.toBeNull(), { timeout: 15_000 });
  expect(creates.filter((f) => f.action === "create").map((f) => f.args)).toEqual([{ from: { new: "vmbench" }, runtime: "vm", size: { cpus: 3, disk: "35G" } }]);
});

test("Hosts lists this worker's, and a host's page refuses Destroy naming its running agents", async () => {
  const { user } = await open("#/settings");
  await user.click(await waitFor(() => $("#settings-hosts")!));
  await screen.findByRole("heading", { name: "Hosts", level: 1 });
  const lab = await waitFor(() => $("#host-row-lab", hostsEl())!);
  await waitFor(() => expect(lab).toHaveTextContent("VM · Running"));
  expect($(".host-sizes", lab)).toHaveTextContent(/^2 CPUs · 4 GB · 40 GB$/);
  expect($("#host-row-tiny", hostsEl())).toHaveTextContent("Micro VM · Stopped");
  await user.click(lab);
  await waitFor(() => expect($("#host-state dd")).toHaveTextContent(/^Running$/));
  await waitFor(() => expect($("#host-disk-used dd")).toHaveTextContent(/^12\.1 GB of 40 GB$/));
  expect($("#host-start")).toBeNull();
  await user.click($("#host-destroy")!);
  await waitFor(() => expect(dialog().getByText(/Its worker leaves the fleet, and its VM and every disk of it are deleted\./)).toBeInTheDocument());
  await user.click(dialog().getByRole("button", { name: "Destroy lab" }));
  const busy = await screen.findByRole("dialog", { name: "Agents run on lab" });
  await waitFor(() => expect(texts("li", busy)).toEqual(["Fix login", "Review PR"]));
  expect(within(busy).getByText(/Stop them first\./)).toBeInTheDocument();
});

test("a stopped host starts through its job's steps, and one destroyed leaves the list", async () => {
  const { user } = await open("#/hosts/_/tiny");
  await waitFor(() => expect($("#host-state dd")).toHaveTextContent(/^Stopped$/));
  await user.click($("#host-start")!);
  await waitFor(() => expect(texts(".job__step")).toEqual(["Start the VM", "Wait for its worker to link"]));
  await waitFor(() => expect($("#host-state dd")).toHaveTextContent(/^Running$/), { timeout: 15_000 });
  await waitFor(() => expect($("#host-worker dd")).toHaveTextContent(/^Linked$/));
  await user.click($("#host-destroy")!);
  await user.click(await waitFor(() => dialog().getByRole("button", { name: "Destroy tiny" })));
  await waitFor(() => expect(location.hash).toMatch(/#\/hosts$/), { timeout: 15_000 });
  await waitFor(() => expect($("#host-row-tiny", hostsEl())).toBeNull(), { timeout: 15_000 });
});

test("with a fleet, each worker has its section, and a host made on another follows its job there", async () => {
  const asked = sentFrames(["hosts"]);
  const { user } = await open("#/hosts", ["/fleet?on"]);
  // Relayed through desk: asked once without `at`, once with it, shown once.
  await waitFor(() => expect(texts(".hosts-section .q-section__title", hostsEl())).toEqual(["desk", "vm"]));
  await waitFor(() => expect(within(hostsEl()).getByRole("region", { name: "vm" })).toHaveTextContent("None made here."));
  await user.click($("#hosts-new")!);
  const sheetEl = () => screen.getByRole("dialog", { name: "New host" });
  const sheet = () => within(sheetEl());
  await user.selectOptions(await waitFor(() => sheet().getByLabelText("Made by")), "vm");
  await waitFor(() => expect(options(sheet().getByLabelText("Kind"))).toEqual(["VM", "Micro VM"]));
  await user.selectOptions(sheet().getByLabelText("Kind"), "microvm");
  await waitFor(() => expect($("#host-cpus .stepper__value", sheetEl())).toHaveTextContent(/^2$/));
  expect(sheet().getByText(/Micro VM: starts in seconds, runs agents only\./)).toBeInTheDocument();
  await user.type(sheet().getByLabelText("Name"), "burst");
  await user.click($("#host-create", sheetEl())!);
  await waitFor(() => expect(sheet().getByText(/burst is linked\. Its agents show with the fleet’s\./)).toBeInTheDocument(), { timeout: 20_000 });
  expect(asked.find((f) => f.action === "create")?.args).toEqual({ name: "burst", kind: "microvm", at: "vm" });
  await user.click(sheet().getByRole("button", { name: "Done" }));
  await waitFor(() => expect($("#host-row-burst", within(hostsEl()).getByRole("region", { name: "vm" }))).toHaveTextContent("Micro VM · Running"), { timeout: 15_000 });
  await user.click($("#host-row-burst", hostsEl())!);
  await waitFor(() => expect(location.hash).toMatch(/#\/hosts\/vm\/burst$/));
  await waitFor(() => expect($("#host-made-by dd")).toHaveTextContent(/^vm$/));
}, 40_000);

test("a host page on another worker shows a job another device started there, and its end", async () => {
  const { user } = await open("#/hosts", ["/fleet?on", "/hosts?at=vm&add=edge"]);
  await user.click(await waitFor(() => $("#host-row-edge", hostsEl())!));
  await waitFor(() => expect($("#host-state dd")).toHaveTextContent(/^Stopped$/));
  // Another device starts it: only `jobs list {at: "vm"}` says so.
  await mock("/hosts?at=vm&name=edge&act=start&step=2500");
  await user.click(screen.getByRole("button", { name: "Refresh" }));
  await waitFor(() => expect($("#host-state dd")).toHaveTextContent(/^Busy$/));
  await waitFor(() => expect(texts(".job__step")).toEqual(["Start the VM", "Wait for its worker to link"]));
  expect(all("#host-start, #host-stop, #host-destroy")).toHaveLength(0);
  await waitFor(() => expect($("#host-state dd")).toHaveTextContent(/^Running$/), { timeout: 15_000 });
  await waitFor(() => expect($("#host-stop")).not.toBeNull());
});
