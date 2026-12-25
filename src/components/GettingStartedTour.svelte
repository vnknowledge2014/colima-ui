<script lang="ts">
  import { onMount } from "svelte";
  import TourTooltip from "./TourTooltip.svelte";

  let { onComplete }: {
    onComplete: () => void;
  } = $props();

  interface TourStep {
    targetSelector: string;
    title: string;
    body: string;
    position?: "right" | "bottom" | "left";
  }

  const TOUR_STEPS: TourStep[] = [
    {
      targetSelector: '[data-tour-id="sidebar-nav"]',
      title: "Sidebar Navigation",
      body: "Navigate across five clear groups: Workspace, Docker Resources, Infrastructure, Observe & Secure, and AI & Developer.",
      position: "right",
    },
    {
      targetSelector: '[data-tour-id="nav-dashboard"]',
      title: "Dashboard",
      body: "Monitor VMs, engine resources, and switch Container Modes (Minimum / Normal / Maximum) at a glance.",
      position: "right",
    },
    {
      targetSelector: '[data-tour-id="nav-instances"]',
      title: "Instance Management",
      body: "Create and manage Colima VM instances. Start, stop, restart, or delete instances with configurable resources.",
      position: "right",
    },
    {
      targetSelector: '[data-tour-id="nav-containers"]',
      title: "Containers & Modes",
      body: "Manage Docker containers and switch instantaneously between Minimum, Normal, and Maximum modes that remember your last-used containers.",
      position: "right",
    },
    {
      targetSelector: '[data-tour-id="nav-terminal"]',
      title: "Terminal Access",
      body: "SSH into your Colima instances or open interactive container shells directly inside tabbed PTY sessions.",
      position: "right",
    },
    {
      targetSelector: '[data-tour-id="nav-settings"]',
      title: "Settings (⌘,)",
      body: "Pinned in the footer and organized into 5 searchable categories: General, Runtime & Containers, Registries & Security, AI & Decision Engine, and Protocol & Extensions.",
      position: "right",
    },
  ];

  let currentStep = $state(0);
  let targetRect = $state<DOMRect | null>(null);
  let tooltipPos = $state({ left: 0, top: 0 });

  function updatePosition() {
    const step = TOUR_STEPS[currentStep];
    const el = document.querySelector(step.targetSelector);
    if (!el) return;

    const rect = el.getBoundingClientRect();
    targetRect = rect;

    // Position tooltip to the right of the target
    const tooltipWidth = 320;
    const tooltipHeight = 200;
    const gap = 16;
    let left = rect.right + gap;
    let top = rect.top;

    // If no room on right, position below
    if (left + tooltipWidth > window.innerWidth) {
      left = rect.left;
      top = rect.bottom + gap;
    }

    // Ensure tooltip stays in viewport
    if (top + tooltipHeight > window.innerHeight) {
      top = window.innerHeight - tooltipHeight - 20;
    }
    if (left < 10) left = 10;
    if (top < 10) top = 10;

    tooltipPos = { left, top };
  }

  $effect(() => {
    // Re-run when currentStep changes
    void currentStep;
    updatePosition();
  });

  onMount(() => {
    updatePosition();
    window.addEventListener("resize", updatePosition);
    return () => {
      window.removeEventListener("resize", updatePosition);
    };
  });

  $effect(() => {
    updatePosition();
  });

  function handleNext() {
    if (currentStep < TOUR_STEPS.length - 1) {
      currentStep += 1;
    } else {
      onComplete();
    }
  }

  function handlePrev() {
    if (currentStep > 0) {
      currentStep -= 1;
    }
  }

  let step = $derived(TOUR_STEPS[currentStep]);
  const padding = 6;

  let clipPath = $derived(
    targetRect
      ? `polygon(
          0% 0%, 0% 100%, 100% 100%, 100% 0%, 0% 0%,
          ${targetRect.left - padding}px ${targetRect.top - padding}px,
          ${targetRect.right + padding}px ${targetRect.top - padding}px,
          ${targetRect.right + padding}px ${targetRect.bottom + padding}px,
          ${targetRect.left - padding}px ${targetRect.bottom + padding}px,
          ${targetRect.left - padding}px ${targetRect.top - padding}px
        )`
      : "none"
  );
</script>

<div class="tour-overlay">
  <!-- Dark backdrop with spotlight hole -->
  <div
    class="tour-backdrop"
    style="clip-path: {clipPath};"
    onclick={handleNext}
  ></div>

  <!-- Highlight ring around target -->
  {#if targetRect}
    <div
      class="tour-highlight"
      style="left: {targetRect.left - padding}px; top: {targetRect.top - padding}px; width: {targetRect.width + padding * 2}px; height: {targetRect.height + padding * 2}px;"
    ></div>
  {/if}

  <!-- Tooltip -->
  <TourTooltip
    {step}
    {currentStep}
    totalSteps={TOUR_STEPS.length}
    {tooltipPos}
    {onComplete}
    {handlePrev}
    {handleNext}
  />
</div>
