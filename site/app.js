(() => {
  "use strict";

  const I18N = {
    en: {
      "nav.skip": "Skip to main content",
      "nav.menu": "Menu",
      "nav.showcase": "Showcase",
      "nav.architecture": "Architecture",
      "nav.estimator": "Estimator",
      "nav.install": "Install",
      "nav.download": "Download v0.4.0",
      "hero.title": "Control Colima natively.",
      "hero.lead": "Manage Docker, Kubernetes, Linux VMs, and AI agents through one local GraphProtocol v2.2.0 gateway.",
      "hero.cta_primary": "Download v0.4.0",
      "hero.cta_secondary": "Watch feature demo",
      "film.play": "Play",
      "film.pause": "Pause",
      "film.unmute": "Sound on",
      "film.mute": "Mute",
      "film.replay": "Replay",
      "film.fullscreen": "Fullscreen",
      "cockpit.tab_modes": "Container modes",
      "cockpit.tab_router": "System-1 router",
      "cockpit.apply": "Apply mode",
      "metrics.branches": "NGC branches",
      "metrics.ops": "Typed GraphQL ops",
      "metrics.s1": "System-1 fast path",
      "metrics.cli": "cui CLI local call",
      "showcase.heading": "Watch the feature demo.",
      "showcase.intro": "See live walkthrough footage beside the interactive Container Modes and System-1 router cockpit.",
      "showcase.surfaces_heading": "Real desktop surfaces.",
      "showcase.s_containers": "Container modes",
      "showcase.s_dashboard": "Dashboard",
      "showcase.s_instances": "Instance sync",
      "showcase.s_assistant": "AI assistant",
      "showcase.s_gap": "GAP protocol",
      "showcase.c_containers": "Container Modes switch your running set between Minimum, Normal, and Maximum in one action.",
      "showcase.c_dashboard": "Dashboard tracks running VMs, CPU cores, RAM, Docker counts, and clusters on one screen.",
      "showcase.c_instances": "Instance Sync aligns Colima profiles, allocated resources, and runtime mode badges fast.",
      "showcase.c_assistant": "Command Center pairs zero-token slash commands with six optional AI providers and live context.",
      "showcase.c_gap": "Protocol Settings manage local Unix sockets, MCP, A2A, AG-UI, and hybrid signing keys.",
      "showcase.video_label": "Silent walkthrough of modes, instances, slash commands, and GAP settings.",
      "showcase.pause": "Pause video",
      "showcase.play": "Play video",
      "how.heading": "One local gateway runs everything.",
      "how.p1_lead": "At launch,",
      "how.p1_body": "ColimaUI boots an embedded GraphProtocol v2.2.0 supergraph on your machine. Eight in-process branches expose 321 typed operations for Colima, Docker, Kubernetes, security, network, knowledge bank, system, and sandboxes.",
      "how.p2_lead": "On fast paths,",
      "how.p2_body": "the Neural System-1 router handles slash commands locally with zero output tokens. Complex prompts escalate to your chosen LLM provider through the same audited approval gate.",
      "how.p3_lead": "Under load,",
      "how.p3_body": "an OTP supervisor monitors background workers and restarts stalled tasks automatically. An LMAX-style event ring publishes telemetry snapshots while circuit breakers isolate slow daemons.",
      "how.p4_lead": "On every write,",
      "how.p4_body": "Cedar policy validates permissions and approval requirements before mutating containers or VMs. Each mutation records a hybrid Ed25519 and ML-DSA-65 receipt inside local SQLite.",
      "stats.heading": "Daily commands saved?",
      "stats.label": "Slash commands routed to System-1 per day",
      "stats.unit": "tokens saved / day",
      "install.heading": "Install ColimaUI v0.4.0.",
      "install.intro": "Install natively on macOS, Linux, or NixOS with build-provenance attestations, or connect AI agents over MCP and GAP.",
      "install.brew_label": "Apple Silicon Homebrew (signed) & attestation",
      "install.gatekeeper_label": "Clear quarantine for unsigned direct DMG",
      "install.deb_label": "Debian / Ubuntu (.deb package)",
      "install.appimage_label": "Universal AppImage",
      "install.nix_run_label": "Run AppImage immediately (appimage-run)",
      "install.nix_cfg_label": "Declarative /etc/nixos/configuration.nix",
      "install.nix_flake_label": "Reproducible flake devShell & Wayland tip",
      "install.mcp_label": "MCP stdio server config",
      "install.gap_label": "Master supergraph peer (gap.toml)",
      "faq.heading": "Common questions.",
      "faq.q1": "Unsigned macOS DMG warning?",
      "faq.a1": "Direct GitHub DMGs are unsigned today. Open System Settings, choose Privacy and Security, and click Open Anyway, or run xattr -cr /Applications/ColimaUI.app. Every artifact ships SHA256SUMS.txt and GitHub build-provenance attestations.",
      "faq.q_nixos": "Running ColimaUI on NixOS?",
      "faq.a_nixos": "Run the official AppImage via appimage-run, or enable programs.appimage and programs.nix-ld inside configuration.nix. Use nix develop github:vnknowledge2014/omni-colima-ui to build from source, and set WEBKIT_DISABLE_DMABUF_RENDERER=1 if Wayland or NVIDIA renders a blank window.",
      "faq.q2": "How do System-1 and LLM providers share work?",
      "faq.a2": "System-1 handles deterministic routing and slash commands such as /status, /ps, /mode, and /diagnose with zero output tokens. Your configured LLM provider runs only when a prompt needs reasoning, root-cause analysis, or multi-step planning.",
      "faq.q3": "Can ColimaUI act as a child subgraph for another agent?",
      "faq.a3": "Yes. ColimaUI binds a local Unix domain socket (Model C) and supports serverless stdio peer transport (Model B) for master supergraph federation. New peers default to read-only tier T2 until you promote them explicitly.",
      "faq.q4": "Does Container Modes sync with VM resources?",
      "faq.a4": "Yes. Each mode stores your last-used container set alongside CPU and RAM targets generated from host hardware. Switching modes updates containers fast and optionally resizes the Colima VM profile.",
      "faq.q5": "Which platforms and licenses does ColimaUI use?",
      "faq.a5": "ColimaUI runs natively on macOS Apple Silicon, macOS Intel, Linux x86_64, and NixOS. All core desktop, TUI, CLI, MCP, and A2A features are MIT licensed, local-first, and require no account.",
      "cta.pre": "Start profile",
      "cta.mid": "locally",
      "cta.btn": "Copy command",
    },
    vi: {
      "nav.skip": "Chuyển đến nội dung chính",
      "nav.menu": "Menu",
      "nav.showcase": "Giao diện",
      "nav.architecture": "Kiến trúc",
      "nav.estimator": "Ước tính",
      "nav.install": "Cài đặt",
      "nav.download": "Tải v0.4.0",
      "hero.title": "Điều khiển Colima gốc.",
      "hero.lead": "Quản lý Docker, Kubernetes, máy ảo Linux và AI agent qua một cổng GraphProtocol v2.2.0 ngay trên máy bạn.",
      "hero.cta_primary": "Tải v0.4.0",
      "hero.cta_secondary": "Xem demo tính năng",
      "film.play": "Phát",
      "film.pause": "Tạm dừng",
      "film.unmute": "Bật tiếng",
      "film.mute": "Tắt tiếng",
      "film.replay": "Xem lại",
      "film.fullscreen": "Toàn màn hình",
      "cockpit.tab_modes": "Chế độ container",
      "cockpit.tab_router": "Bộ định tuyến System-1",
      "cockpit.apply": "Áp dụng chế độ",
      "metrics.branches": "Nhánh NGC",
      "metrics.ops": "Phép toán GraphQL",
      "metrics.s1": "Đường nhanh System-1",
      "metrics.cli": "Lệnh CLI cui nội bộ",
      "showcase.heading": "Xem video demo tính năng.",
      "showcase.intro": "Xem bản quay thực tế song song bảng điều khiển tương tác Container Modes và System-1 router.",
      "showcase.surfaces_heading": "Ảnh chụp thực tế từ desktop.",
      "showcase.s_containers": "Chế độ container",
      "showcase.s_dashboard": "Tổng quan",
      "showcase.s_instances": "Đồng bộ instance",
      "showcase.s_assistant": "Trợ lý AI",
      "showcase.s_gap": "Giao thức GAP",
      "showcase.c_containers": "Chuyển nhanh tập container giữa Minimum, Normal và Maximum chỉ với một thao tác.",
      "showcase.c_dashboard": "Theo dõi VM đang chạy, CPU, RAM, số lượng Docker và cluster trên một màn hình.",
      "showcase.c_instances": "Đồng bộ cấu hình Colima, tài nguyên cấp phát và nhãn chế độ ngay lập tức.",
      "showcase.c_assistant": "Kết hợp slash command 0 token với 6 nhà cung cấp AI tùy chọn và ngữ cảnh trực tiếp.",
      "showcase.c_gap": "Quản lý Unix socket nội bộ, MCP, A2A, AG-UI và khóa ký lai Ed25519 + ML-DSA-65.",
      "showcase.video_label": "Video quay trực tiếp chế độ container, instance, slash command và cài đặt GAP.",
      "showcase.pause": "Tạm dừng",
      "showcase.play": "Phát video",
      "how.heading": "Một cổng nội bộ điều phối tất cả.",
      "how.p1_lead": "Khi khởi động,",
      "how.p1_body": "ColimaUI bật supergraph GraphProtocol v2.2.0 nhúng sẵn trên máy. Tám nhánh nội tiến trình cung cấp 321 phép toán có kiểu cho Colima, Docker, Kubernetes, bảo mật, mạng, kho tri thức, hệ thống và sandbox.",
      "how.p2_lead": "Trên đường nhanh,",
      "how.p2_body": "bộ định tuyến Neural System-1 xử lý slash command tại chỗ với 0 token đầu ra. Các yêu cầu phức tạp mới chuyển tiếp sang LLM qua cùng một cổng phê duyệt có kiểm toán.",
      "how.p3_lead": "Khi tải cao,",
      "how.p3_body": "OTP supervisor giám sát worker nền và tự khởi động lại tác vụ kẹt. Vòng sự kiện kiểu LMAX đẩy snapshot tức thì trong khi circuit breaker cô lập daemon chậm.",
      "how.p4_lead": "Với mỗi thao tác ghi,",
      "how.p4_body": "chính sách Cedar kiểm tra quyền trước khi thay đổi container hoặc VM. Mọi mutation đều lưu biên lai chữ ký lai Ed25519 và ML-DSA-65 vào SQLite nội bộ.",
      "stats.heading": "Lệnh tiết kiệm mỗi ngày?",
      "stats.label": "Số slash command xử lý bởi System-1 mỗi ngày",
      "stats.unit": "token tiết kiệm / ngày",
      "install.heading": "Cài đặt ColimaUI v0.4.0.",
      "install.intro": "Cài đặt gốc trên macOS, Linux hoặc NixOS kèm chứng thực nguồn gốc, hoặc kết nối AI agent qua MCP và GAP.",
      "install.brew_label": "Homebrew Apple Silicon (đã ký) & attestation",
      "install.gatekeeper_label": "Gỡ cách ly cho bản DMG trực tiếp chưa ký",
      "install.deb_label": "Debian / Ubuntu (gói .deb)",
      "install.appimage_label": "AppImage đa bản phân phối",
      "install.nix_run_label": "Chạy ngay AppImage trên NixOS (appimage-run)",
      "install.nix_cfg_label": "Cấu hình khai báo /etc/nixos/configuration.nix",
      "install.nix_flake_label": "Môi trường flake devShell & mẹo Wayland",
      "install.mcp_label": "Cấu hình máy chủ MCP stdio",
      "install.gap_label": "Kết nối supergraph tổng (gap.toml)",
      "faq.heading": "Câu hỏi thường gặp.",
      "faq.q1": "Cảnh báo macOS khi mở DMG?",
      "faq.a1": "Bản DMG tải trực tiếp trên GitHub hiện chưa ký Developer ID. Hãy mở System Settings → Privacy & Security → Open Anyway hoặc chạy xattr -cr /Applications/ColimaUI.app. Mọi tệp đều có SHA256SUMS.txt và attestation của GitHub.",
      "faq.q_nixos": "Chạy ColimaUI trên NixOS thế nào?",
      "faq.a_nixos": "Chạy trực tiếp tệp AppImage qua appimage-run hoặc bật programs.appimage và programs.nix-ld trong configuration.nix. Dùng nix develop github:vnknowledge2014/omni-colima-ui để build từ mã nguồn, và đặt WEBKIT_DISABLE_DMABUF_RENDERER=1 nếu Wayland/NVIDIA hiển thị màn hình trắng.",
      "faq.q2": "System-1 và LLM phối hợp công việc ra sao?",
      "faq.a2": "System-1 xử lý định tuyến và các lệnh /status, /ps, /mode, /diagnose với 0 token đầu ra. LLM chỉ được gọi khi câu hỏi cần suy luận sâu, tìm nguyên nhân lỗi hoặc lập kế hoạch nhiều bước.",
      "faq.q3": "ColimaUI có làm subgraph con cho agent khác không?",
      "faq.a3": "Có. ColimaUI mở Unix domain socket nội bộ (Model C) và hỗ trợ peer stdio serverless (Model B) cho liên kết supergraph tổng. Peer mới mặc định chỉ đọc ở mức T2 cho đến khi bạn cấp quyền rõ ràng.",
      "faq.q4": "Chế độ container có đồng bộ với tài nguyên VM không?",
      "faq.a4": "Có. Mỗi chế độ lưu tập container dùng lần cuối cùng mục tiêu CPU và RAM theo phần cứng máy. Khi đổi chế độ, container và cấu hình Colima được đồng bộ nhanh.",
      "faq.q5": "ColimaUI hỗ trợ nền tảng nào và dùng giấy phép gì?",
      "faq.a5": "ColimaUI chạy gốc trên macOS Apple Silicon, macOS Intel, Linux x86_64 và NixOS. Mọi tính năng desktop, TUI, CLI, MCP và A2A đều theo giấy phép MIT, chạy ưu tiên nội bộ và không cần tài khoản.",
      "cta.pre": "Mở profile",
      "cta.mid": "nội bộ",
      "cta.btn": "Sao chép lệnh",
    },
  };

  let currentLang = "en";
  try {
    const savedLang = localStorage.getItem("colimaui-site-lang");
    if (savedLang === "vi" || savedLang === "en") currentLang = savedLang;
  } catch (_) {}

  const promoVideo = document.getElementById("promo-video");
  const filmPlayBtn = document.getElementById("film-play-btn");
  const filmSoundBtn = document.getElementById("film-sound-btn");
  const filmReplayBtn = document.getElementById("film-replay-btn");
  const filmFullBtn = document.getElementById("film-full-btn");
  const filmProgress = document.getElementById("film-progress-fill");
  const filmTime = document.getElementById("film-time");
  const chapterBtns = Array.from(document.querySelectorAll(".chapter-btn"));

  const video = document.getElementById("walkthrough-video");
  const videoToggle = document.getElementById("video-toggle");
  const surfaceCaption = document.getElementById("surface-caption");
  const slider = document.getElementById("cmd-slider");

  function formatSec(sec) {
    const s = Math.max(0, Math.floor(sec || 0));
    const m = Math.floor(s / 60);
    const r = s % 60;
    return `${m}:${String(r).padStart(2, "0")}`;
  }

  function syncFilmUI() {
    if (!promoVideo) return;
    const dict = I18N[currentLang];
    if (filmPlayBtn) {
      filmPlayBtn.textContent = promoVideo.paused ? dict["film.play"] : dict["film.pause"];
      filmPlayBtn.setAttribute("aria-pressed", String(promoVideo.paused));
    }
    if (filmSoundBtn) {
      filmSoundBtn.textContent = promoVideo.muted ? dict["film.unmute"] : dict["film.mute"];
      filmSoundBtn.setAttribute("aria-pressed", String(promoVideo.muted));
    }
    const dur = Number.isFinite(promoVideo.duration) && promoVideo.duration > 0 ? promoVideo.duration : 28.5;
    const cur = promoVideo.currentTime || 0;
    if (filmProgress) {
      filmProgress.style.transform = `scaleX(${Math.min(1, cur / dur)})`;
    }
    if (filmTime) {
      filmTime.textContent = `${formatSec(cur)} / ${formatSec(dur)}`;
    }
    let activeChapter = chapterBtns[0];
    for (const btn of chapterBtns) {
      const target = Number(btn.getAttribute("data-seek") || 0);
      if (cur >= target - 0.15) activeChapter = btn;
    }
    chapterBtns.forEach((btn) => btn.classList.toggle("is-active", btn === activeChapter));
  }

  function applyLang(lang) {
    currentLang = lang;
    document.documentElement.lang = lang;
    try { localStorage.setItem("colimaui-site-lang", lang); } catch (_) {}
    const dict = I18N[lang];
    document.querySelectorAll("[data-i18n]").forEach((el) => {
      const key = el.getAttribute("data-i18n");
      if (key && dict[key]) el.textContent = dict[key];
    });
    updateSliderText(Number(slider?.value || 120));
    syncFilmUI();
    if (video && videoToggle) {
      videoToggle.textContent = video.paused ? dict["showcase.play"] : dict["showcase.pause"];
    }
    const activeSurfaceBtn = document.querySelector(".surface-btn.is-active");
    if (activeSurfaceBtn && surfaceCaption) {
      const k = `showcase.c_${activeSurfaceBtn.getAttribute("data-surface")}`;
      if (dict[k]) surfaceCaption.textContent = dict[k];
    }
  }

  /* 0. Apple-style launch film controls */
  if (promoVideo) {
    promoVideo.addEventListener("timeupdate", syncFilmUI);
    promoVideo.addEventListener("loadedmetadata", syncFilmUI);
    promoVideo.addEventListener("play", syncFilmUI);
    promoVideo.addEventListener("pause", syncFilmUI);
    promoVideo.addEventListener("volumechange", syncFilmUI);

    if (matchMedia("(prefers-reduced-motion: no-preference)").matches) {
      promoVideo.play().catch(() => syncFilmUI());
    } else {
      syncFilmUI();
    }

    filmPlayBtn?.addEventListener("click", () => {
      if (promoVideo.paused) {
        promoVideo.play().catch(() => {});
      } else {
        promoVideo.pause();
      }
      syncFilmUI();
    });

    filmSoundBtn?.addEventListener("click", () => {
      promoVideo.muted = !promoVideo.muted;
      if (!promoVideo.muted && promoVideo.paused) {
        promoVideo.play().catch(() => {});
      }
      syncFilmUI();
    });

    filmReplayBtn?.addEventListener("click", () => {
      promoVideo.currentTime = 0;
      promoVideo.play().catch(() => {});
      syncFilmUI();
    });

    filmFullBtn?.addEventListener("click", () => {
      const target = promoVideo.requestFullscreen ? promoVideo : document.querySelector(".film-theater");
      target?.requestFullscreen?.().catch(() => {});
    });

    chapterBtns.forEach((btn) => {
      btn.addEventListener("click", () => {
        const seek = Number(btn.getAttribute("data-seek") || 0);
        promoVideo.currentTime = seek;
        promoVideo.play().catch(() => {});
        syncFilmUI();
      });
    });
  }

  /* 1. Responsive navbar measurement (modern-web-guidance) */
  const header = document.getElementById("site-header");
  const headerInner = header?.querySelector(".header-inner");
  const siteMenu = document.getElementById("site-menu");
  let lastCollapsedWidth = 0;

  function syncHeaderLayout(force = false) {
    if (!header || !headerInner || !siteMenu) return;
    const width = header.getBoundingClientRect().width;
    if (!force && !header.classList.contains("is-wide") && width <= lastCollapsedWidth) return;

    const wasOpen = siteMenu.matches?.(":popover-open");
    header.classList.add("is-measuring", "is-wide");
    siteMenu.removeAttribute("popover");
    const fits = headerInner.scrollWidth <= headerInner.clientWidth + 1;
    if (!fits) {
      header.classList.remove("is-wide");
      siteMenu.setAttribute("popover", "auto");
      lastCollapsedWidth = width;
      if (wasOpen && typeof siteMenu.showPopover === "function") {
        siteMenu.showPopover();
      }
    } else {
      lastCollapsedWidth = 0;
    }
    requestAnimationFrame(() => header.classList.remove("is-measuring"));
  }

  if (header && typeof ResizeObserver !== "undefined") {
    const ro = new ResizeObserver(() => syncHeaderLayout(false));
    ro.observe(header);
    if (siteMenu) ro.observe(siteMenu);
  }
  requestAnimationFrame(() => syncHeaderLayout(true));

  /* 2. Two-state theme toggle (modern-web-guidance) */
  const metaScheme = document.querySelector('meta[name="color-scheme"]');
  const themeToggle = document.getElementById("theme-toggle");

  function systemScheme() {
    return matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }

  function currentRenderedScheme() {
    const val = metaScheme?.getAttribute("content");
    return val === "dark" || val === "light" ? val : systemScheme();
  }

  themeToggle?.addEventListener("click", () => {
    const target = currentRenderedScheme() === "dark" ? "light" : "dark";
    try {
      if (target === systemScheme()) {
        localStorage.removeItem("color-scheme");
        metaScheme?.setAttribute("content", "light dark");
      } else {
        localStorage.setItem("color-scheme", target);
        metaScheme?.setAttribute("content", target);
      }
    } catch (_) {
      metaScheme?.setAttribute("content", target);
    }
  });

  window.addEventListener("storage", (ev) => {
    if (ev.key === "color-scheme") {
      metaScheme?.setAttribute("content", ev.newValue ?? "light dark");
    }
  });

  /* 3. Language toggle */
  document.getElementById("lang-toggle")?.addEventListener("click", () => {
    applyLang(currentLang === "en" ? "vi" : "en");
    syncHeaderLayout(true);
  });

  /* 4. Live Interactive Cockpit: Tabs, Modes & System-1 Router */
  const cockpitTabs = Array.from(document.querySelectorAll(".cockpit-tab"));
  cockpitTabs.forEach((tab) => {
    tab.addEventListener("click", () => {
      const targetId = tab.getAttribute("aria-controls");
      cockpitTabs.forEach((t) => {
        const active = t === tab;
        t.classList.toggle("is-active", active);
        t.setAttribute("aria-selected", String(active));
        const panel = document.getElementById(t.getAttribute("aria-controls") || "");
        if (panel) panel.hidden = !active;
      });
      if (targetId === "panel-router") {
        document.getElementById("panel-router")?.querySelector(".router-chip.is-selected")?.dispatchEvent(new Event("sync"));
      }
    });
  });

  const MODES = {
    minimum: {
      title: "Plan for Minimum mode",
      cpu: "2 / 8 cores",
      cpuRatio: 0.25,
      ram: "4 / 32 GiB",
      ramRatio: 0.125,
      diff: [
        { cls: "diff-keep", text: "= Keep searxng (light search)" },
        { cls: "diff-stop", text: "- Stop surrealdb, surrealist" },
        { cls: "diff-stop", text: "- Stop postgres, redis, worker" },
      ],
      hash: "rcpt-min-8f2a9c",
    },
    normal: {
      title: "Plan for Normal mode",
      cpu: "4 / 8 cores",
      cpuRatio: 0.5,
      ram: "12 / 32 GiB",
      ramRatio: 0.375,
      diff: [
        { cls: "diff-keep", text: "= Keep searxng" },
        { cls: "diff-start", text: "+ Start surrealdb, surrealist" },
        { cls: "diff-stop", text: "- Stop postgres, redis, worker" },
      ],
      hash: "rcpt-nor-4d91e2",
    },
    maximum: {
      title: "Plan for Maximum mode",
      cpu: "8 / 8 cores",
      cpuRatio: 1,
      ram: "32 / 32 GiB",
      ramRatio: 1,
      diff: [
        { cls: "diff-keep", text: "= Keep searxng, surrealdb, surrealist" },
        { cls: "diff-start", text: "+ Start postgres, redis, worker" },
        { cls: "diff-start", text: "+ Sync Colima VM target to 8C / 32G" },
      ],
      hash: "rcpt-max-2c7b11",
    },
  };

  let activeMode = "minimum";
  const modeBtns = Array.from(document.querySelectorAll(".mode-btn"));
  const cpuVal = document.getElementById("meter-cpu-val");
  const cpuBar = document.getElementById("meter-cpu-bar");
  const ramVal = document.getElementById("meter-ram-val");
  const ramBar = document.getElementById("meter-ram-bar");
  const diffTitle = document.getElementById("diff-title");
  const diffBadge = document.getElementById("diff-badge");
  const diffList = document.getElementById("diff-list");
  const modeReceipt = document.getElementById("mode-receipt");

  function renderMode(modeKey) {
    const m = MODES[modeKey];
    if (!m) return;
    activeMode = modeKey;
    modeBtns.forEach((b) => {
      const active = b.getAttribute("data-mode") === modeKey;
      b.classList.toggle("is-selected", active);
      b.setAttribute("aria-pressed", String(active));
    });
    if (cpuVal) cpuVal.textContent = m.cpu;
    if (cpuBar) cpuBar.style.transform = `scaleX(${m.cpuRatio})`;
    if (ramVal) ramVal.textContent = m.ram;
    if (ramBar) ramBar.style.transform = `scaleX(${m.ramRatio})`;
    if (diffTitle) diffTitle.textContent = m.title;
    if (diffBadge) diffBadge.textContent = "Ready to apply";
    if (diffList) {
      diffList.replaceChildren();
      m.diff.forEach((item) => {
        const li = document.createElement("li");
        li.className = item.cls;
        li.textContent = item.text;
        diffList.appendChild(li);
      });
    }
    if (modeReceipt) modeReceipt.textContent = "vc: ed25519 + ml-dsa-65 · ready";
  }

  modeBtns.forEach((btn) => {
    btn.addEventListener("click", () => renderMode(btn.getAttribute("data-mode") || "minimum"));
  });

  document.getElementById("apply-mode-btn")?.addEventListener("click", () => {
    const m = MODES[activeMode];
    if (!m) return;
    if (diffBadge) diffBadge.textContent = "Applied locally";
    if (modeReceipt) modeReceipt.textContent = `signed: ${m.hash} · ALLOW`;
  });

  const ROUTES = {
    status: {
      engine: "System-1 local",
      tokens: "0 tokens",
      latency: "68 ms",
      policy: "Cedar ALLOW",
      note: "Handled directly on your Mac with zero LLM calls and zero output tokens.",
      json: '{\n  "op": "gapStatus",\n  "protocol": "2.2.0",\n  "branches": 8,\n  "operations": 321,\n  "supervisor": "9/9 workers healthy",\n  "eventRing": "capacity 256 (0 drops)"\n}',
    },
    ps: {
      engine: "System-1 local",
      tokens: "0 tokens",
      latency: "34 ms",
      policy: "Cedar ALLOW",
      note: "Reads live Bollard container state from the local supervisor cache.",
      json: '{\n  "op": "containers",\n  "running": 3,\n  "stopped": 1,\n  "mode": "minimum"\n}',
    },
    mode: {
      engine: "System-1 + Approval",
      tokens: "0 tokens",
      latency: "118 ms",
      policy: "Approval v2",
      note: "Builds a reversible start/stop plan and waits for one explicit Approve click.",
      json: '{\n  "op": "switchContainerMode",\n  "target": "minimum",\n  "stop": ["surrealdb", "surrealist"],\n  "keep": ["searxng"]\n}',
    },
    diagnose: {
      engine: "System-1 local",
      tokens: "0 tokens",
      latency: "92 ms",
      policy: "Cedar ALLOW",
      note: "Runs deterministic Docker, Colima, and socket checks without calling an LLM.",
      json: '{\n  "op": "systemCheck",\n  "dockerApi": "1.54 OK",\n  "colima": "0.10.3 running",\n  "exited": ["surrealdb (code 0)"]\n}',
    },
    explain: {
      engine: "LLM escalation",
      tokens: "420 tokens",
      latency: "1.4 s",
      policy: "Cedar ALLOW",
      note: "Natural-language debugging escalates to your selected AI provider with redacted logs.",
      json: '{\n  "op": "agentEscalation",\n  "provider": "ollama-local",\n  "reason": "Open-ended root-cause analysis",\n  "receipt": "ed25519 + ml-dsa-65"\n}',
    },
  };

  const routerChips = Array.from(document.querySelectorAll(".router-chip"));
  const routeEngine = document.getElementById("route-engine");
  const routeTokens = document.getElementById("route-tokens");
  const routeLatency = document.getElementById("route-latency");
  const routePolicy = document.getElementById("route-policy");
  const routePayload = document.getElementById("route-payload");
  const routeNote = document.getElementById("route-note");

  routerChips.forEach((chip) => {
    chip.addEventListener("click", () => {
      const key = chip.getAttribute("data-cmd") || "status";
      const data = ROUTES[key];
      if (!data) return;
      routerChips.forEach((c) => c.classList.toggle("is-selected", c === chip));
      if (routeEngine) routeEngine.textContent = data.engine;
      if (routeTokens) routeTokens.textContent = data.tokens;
      if (routeLatency) routeLatency.textContent = data.latency;
      if (routePolicy) routePolicy.textContent = data.policy;
      if (routePayload) routePayload.textContent = data.json;
      if (routeNote) routeNote.textContent = data.note;
    });
  });

  /* 5. Showcase live sheet switcher + feature walkthrough video toggle */
  const SURFACES = {
    containers: { src: "./assets/containers-modes.webp", alt: "ColimaUI Containers page showing Minimum, Normal, and Maximum mode bar" },
    dashboard: { src: "./assets/dashboard.webp", alt: "ColimaUI Dashboard showing VMs, CPU, RAM, and Docker resource counts" },
    instances: { src: "./assets/instances-sync.webp", alt: "ColimaUI Instances page synchronized with active runtime mode" },
    assistant: { src: "./assets/ai-assistant.webp", alt: "ColimaUI AI Assistant panel with zero-token slash command palette" },
    gap: { src: "./assets/gap-protocol.webp", alt: "ColimaUI Protocol settings showing Unix socket, MCP, A2A, and hybrid signing keys" },
  };

  const mainImg = document.getElementById("showcase-main-img");
  const surfaceTriggers = Array.from(document.querySelectorAll("[data-surface]"));

  function selectSurface(key) {
    const info = SURFACES[key];
    if (!info || !mainImg) return;
    mainImg.style.opacity = "0.25";
    setTimeout(() => {
      mainImg.src = info.src;
      mainImg.alt = info.alt;
      mainImg.style.opacity = "1";
    }, 100);
    surfaceTriggers.forEach((el) => {
      const active = el.getAttribute("data-surface") === key;
      el.classList.toggle("is-active", active);
      if (el.getAttribute("role") === "tab") {
        el.setAttribute("aria-selected", String(active));
      }
    });
    if (surfaceCaption && I18N[currentLang][`showcase.c_${key}`]) {
      surfaceCaption.textContent = I18N[currentLang][`showcase.c_${key}`];
    }
  }

  surfaceTriggers.forEach((el) => {
    el.addEventListener("click", () => selectSurface(el.getAttribute("data-surface") || "containers"));
  });

  function loadWalkthroughVideo() {
    if (!video) return;
    const src = video.getAttribute("data-src");
    if (src && !video.getAttribute("src")) {
      video.setAttribute("src", src);
      video.load();
    }
    video.play().then(() => {
      if (videoToggle) {
        videoToggle.setAttribute("aria-pressed", "false");
        videoToggle.textContent = I18N[currentLang]["showcase.pause"];
      }
    }).catch(() => {});
  }

  function toggleWalkthroughVideo() {
    if (!video) return;
    if (!video.getAttribute("src")) {
      loadWalkthroughVideo();
      return;
    }
    if (video.paused) {
      video.play().catch(() => {});
      if (videoToggle) {
        videoToggle.setAttribute("aria-pressed", "false");
        videoToggle.textContent = I18N[currentLang]["showcase.pause"];
      }
    } else {
      video.pause();
      if (videoToggle) {
        videoToggle.setAttribute("aria-pressed", "true");
        videoToggle.textContent = I18N[currentLang]["showcase.play"];
      }
    }
  }

  video?.addEventListener("click", toggleWalkthroughVideo);
  videoToggle?.addEventListener("click", toggleWalkthroughVideo);

  /* 6. Interactive SVG Architecture Inspector + Pinned Story highlights */
  const NODE_INFO = {
    clients: {
      caption: "Desktop UI, cui CLI (< 5 ms), MCP stdio/HTTP, and A2A v1.0 share one local gateway.",
      edges: ["edge-c-g"],
    },
    gap: {
      caption: "GAP v2.2.0 composes 8 in-process NGC branches and 321 typed operations behind one local gateway.",
      edges: ["edge-c-g", "edge-g-s1", "edge-g-otp", "edge-g-cedar"],
    },
    s1: {
      caption: "System-1 handles deterministic slash commands with 0 output tokens and escalates open questions to 6 LLM providers.",
      edges: ["edge-g-s1", "edge-s1-rt"],
    },
    otp: {
      caption: "OTP Supervisor monitors 9 background workers while the LMAX-style event ring streams snapshots without lock contention.",
      edges: ["edge-g-otp", "edge-otp-rt", "edge-otp-pf"],
    },
    cedar: {
      caption: "Cedar policy enforces tier T2 read-only defaults for peers and Approval v2 before mutating resources.",
      edges: ["edge-g-cedar", "edge-cd-pf"],
    },
    runtime: {
      caption: "Direct local adapters control Colima VMs, Docker Engine, Kubernetes clusters, and Lima instances.",
      edges: ["edge-s1-rt", "edge-otp-rt"],
    },
    proof: {
      caption: "Every mutation writes a hybrid Ed25519 + ML-DSA-65 W3C VC receipt inside local SQLite.",
      edges: ["edge-otp-pf", "edge-cd-pf"],
    },
  };

  const svgNodes = Array.from(document.querySelectorAll("#arch-svg .svg-node"));
  const svgEdges = Array.from(document.querySelectorAll("#arch-svg .svg-arrow"));
  const diagramCaption = document.getElementById("diagram-caption");
  const stages = Array.from(document.querySelectorAll(".runin-stage"));

  function highlightNode(id) {
    const info = NODE_INFO[id];
    if (!info) return;
    svgNodes.forEach((n) => n.classList.toggle("is-active", n.getAttribute("data-node") === id));
    svgEdges.forEach((e) => e.classList.toggle("is-hot", info.edges.includes(e.id)));
    if (diagramCaption) diagramCaption.textContent = info.caption;
    stages.forEach((s) => s.classList.toggle("is-current", s.getAttribute("data-stage") === id));
  }

  svgNodes.forEach((node) => {
    const activate = () => highlightNode(node.getAttribute("data-node") || "gap");
    node.addEventListener("click", activate);
    node.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" || ev.key === " ") {
        ev.preventDefault();
        activate();
      }
    });
  });

  if (typeof IntersectionObserver !== "undefined" && stages.length) {
    const stageObserver = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.isIntersecting) {
            const st = entry.target.getAttribute("data-stage");
            if (st) highlightNode(st);
          }
        }
      },
      { rootMargin: "-35% 0px -45% 0px", threshold: 0.1 }
    );
    stages.forEach((s) => stageObserver.observe(s));
  }

  /* 7. System-1 Token Savings Slider */
  const sliderOut = document.getElementById("cmd-slider-out");
  const tokensSaved = document.getElementById("tokens-saved");
  const statsFormula = document.getElementById("stats-formula");

  function updateSliderText(count) {
    const total = count * 420;
    if (sliderOut) sliderOut.textContent = String(count);
    if (tokensSaved) tokensSaved.textContent = total.toLocaleString("en-US");
    if (statsFormula) {
      statsFormula.textContent =
        currentLang === "vi"
          ? `${count} lệnh slash × 420 token đầu ra được giữ lại mỗi lượt. Các lệnh nội bộ phản hồi dưới 5 ms.`
          : `${count} routed slash commands times 420 output tokens avoided per LLM round-trip. Direct local calls also run in under 5 ms.`;
    }
  }

  slider?.addEventListener("input", () => updateSliderText(Number(slider.value)));

  /* 8. Install OS Tabs (macOS | Linux | NixOS | AI Agents) */
  const osTabs = Array.from(document.querySelectorAll(".os-tab"));
  function activateOsTab(tab) {
    osTabs.forEach((t) => {
      const active = t === tab;
      t.classList.toggle("is-active", active);
      t.setAttribute("aria-selected", String(active));
      const panel = document.getElementById(t.getAttribute("aria-controls") || "");
      if (panel) panel.hidden = !active;
    });
  }
  osTabs.forEach((tab, idx) => {
    tab.addEventListener("click", () => activateOsTab(tab));
    tab.addEventListener("keydown", (ev) => {
      if (ev.key === "ArrowRight") {
        ev.preventDefault();
        const next = osTabs[(idx + 1) % osTabs.length];
        activateOsTab(next);
        next.focus();
      } else if (ev.key === "ArrowLeft") {
        ev.preventDefault();
        const prev = osTabs[(idx - 1 + osTabs.length) % osTabs.length];
        activateOsTab(prev);
        prev.focus();
      }
    });
  });

  /* 9. Copy snippet buttons */
  document.querySelectorAll(".copy-btn").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const targetId = btn.getAttribute("data-copy-target");
      const text = targetId ? document.getElementById(targetId)?.textContent ?? "" : "";
      if (!text) return;
      try {
        await navigator.clipboard.writeText(text);
        const orig = btn.textContent;
        btn.textContent = currentLang === "vi" ? "Đã chép" : "Copied";
        setTimeout(() => { btn.textContent = orig; }, 1600);
      } catch (_) {}
    });
  });

  /* 10. Inline blank profile launch command form */
  const profileForm = document.getElementById("profile-cmd-form");
  const profileInput = document.getElementById("profile-input");
  const profileHint = document.getElementById("profile-cmd-hint");

  function buildLaunchCmd() {
    const raw = (profileInput?.value || "default").trim();
    const clean = /^[A-Za-z0-9._-]+$/.test(raw) ? raw : "default";
    return `colima start --profile ${clean} && open -a ColimaUI`;
  }

  profileInput?.addEventListener("input", () => {
    if (!profileHint) return;
    const code = document.createElement("code");
    code.textContent = buildLaunchCmd();
    profileHint.replaceChildren(
      document.createTextNode(currentLang === "vi" ? "Lệnh: " : "Copies "),
      code,
      document.createTextNode(currentLang === "vi" ? " vào clipboard." : " to your clipboard.")
    );
  });

  profileForm?.addEventListener("submit", async (ev) => {
    ev.preventDefault();
    const cmd = buildLaunchCmd();
    try {
      await navigator.clipboard.writeText(cmd);
    } catch (_) {}
    if (profileHint) {
      const code = document.createElement("code");
      code.textContent = cmd;
      profileHint.replaceChildren(
        document.createTextNode(currentLang === "vi" ? "Đã sao chép: " : "Copied: "),
        code
      );
    }
  });

  /* 11. Scroll-entry fallback for browsers without CSS view() timeline */
  if (
    typeof CSS !== "undefined" &&
    !CSS.supports("(animation-timeline: view()) and (animation-range: entry)") &&
    matchMedia("(prefers-reduced-motion: no-preference)").matches &&
    typeof IntersectionObserver !== "undefined"
  ) {
    const els = Array.from(document.querySelectorAll(".motion-item"));
    const io = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.isIntersecting) {
            entry.target.style.opacity = "1";
            entry.target.style.transform = "translateY(0)";
            io.unobserve(entry.target);
          }
        }
      },
      { threshold: 0.08 }
    );
    els.forEach((el) => {
      el.style.transform = "translateY(14px)";
      io.observe(el);
    });
  }

  /* 12. Start Taste Skill GSAP scroll stage & weighted wheel smoothing */
  if (window.Stage) {
    window.Stage.smooth();
    window.Stage.init();
  }

  if (currentLang === "vi") applyLang("vi");
})();
