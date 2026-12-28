import { invoke } from "@tauri-apps/api/core";
import { explain, language, t } from "./i18n";
import { $ } from "./window";

const AT_START = "postilla.updates.atStart";
const CHANNEL = "postilla.updates.channel";

const channel = () => (localStorage.getItem(CHANNEL) === "beta" ? "beta" : "stable");

/** `safely` saves the open work and then runs `install`, with nothing else going on. `save` saves again. */
export function startUpdates(
  safely: (install: (save: () => Promise<boolean>) => Promise<void>) => Promise<void>,
): void {
  const atStart = $<HTMLInputElement>("update-at-start");
  const nightly = $<HTMLInputElement>("update-nightly");
  const install = $<HTMLButtonElement>("update-install");

  function offer(version: string) {
    $("update-text").textContent = t("update.found", { version });
    install.hidden = false;
    $("update-page").hidden = true;
    $("update").hidden = false;
  }

  atStart.checked = localStorage.getItem(AT_START) !== "no";
  atStart.onchange = () => localStorage.setItem(AT_START, atStart.checked ? "yes" : "no");
  nightly.checked = channel() === "beta";
  nightly.onchange = () => {
    localStorage.setItem(CHANNEL, nightly.checked ? "beta" : "stable");
    // What was found belongs to the other channel.
    $("update").hidden = true;
    $("update-result").textContent = "";
  };

  $<HTMLButtonElement>("update-check").onclick = async () => {
    const button = $<HTMLButtonElement>("update-check");
    button.disabled = true;
    $("update-result-page").hidden = true;
    $("update-result").textContent = t("update.checking");
    try {
      const version = await invoke<string | null>("check_update", { channel: channel() });
      $("update-result").textContent = version ? "" : t("update.none");
      if (version) {
        // The notice is behind the settings: they close.
        $<HTMLDialogElement>("settings").close();
        offer(version);
      }
    } catch (error) {
      $("update-result").textContent = explain(error);
      $("update-result-page").hidden = false;
    } finally {
      button.disabled = false;
    }
  };

  install.onclick = () =>
    safely(async (save) => {
      const text = $("update-text").textContent;
      install.hidden = true;
      $("update-later").hidden = true;
      $("update-text").textContent = t("update.installing");
      try {
        if (!(await invoke<boolean>("install_update", { language }))) {
          $("update-text").textContent = text;
          install.hidden = false;
        } else if (await save()) {
          await invoke("restart_app");
          // Nothing may be typed while the app closes.
          await new Promise(() => {});
        } else {
          $("update-text").textContent = t("update.nextStart");
        }
      } catch (error) {
        $("update-text").textContent = explain(error);
        $("update-page").hidden = false;
      }
      $("update-later").hidden = false;
    });

  $("update-later").onclick = () => ($("update").hidden = true);
  for (const id of ["update-page", "update-result-page"]) {
    $(id).onclick = () => invoke("open_download_page").catch(() => {});
  }

  // Nobody asked: a failure stays silent.
  if (atStart.checked) {
    invoke<string | null>("check_update", { channel: channel() })
      .then((version) => version && offer(version))
      .catch(() => {});
  }
}
