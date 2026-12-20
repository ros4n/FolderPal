(() => {
  const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  let buying = false;
  for (const button of document.querySelectorAll("[data-buy]")) {
    button.addEventListener("click", async event => {
      event.preventDefault();
      if (buying) return;
      buying = true;
      const message = document.createElement("p");
      document.getElementById("checkout-message")?.remove();
      message.id = "checkout-message";
      message.setAttribute("role","status");
      message.textContent = "Opening Stripe Checkout…";
      document.body.append(message);
      try {
        const response = await fetch("/api/checkout", {method:"POST", headers:{"Content-Type":"application/json"},body:"{}"});
        const data = await response.json();
        if (!response.ok || new URL(data.url).origin !== "https://checkout.stripe.com") throw new Error();
        location.assign(data.url);
      } catch {
        message.textContent = "Checkout is unavailable right now. Please try again later.";
        setTimeout(()=>message.remove(),6000);
        buying=false;
      }
    });
  }
  window.addEventListener("pageshow",()=>{buying=false;document.getElementById("checkout-message")?.remove()});
  for (const link of document.querySelectorAll("[data-download]")) link.href="/download";

  /* ---- Header elevation on scroll ---- */
  const header = document.querySelector(".site-header");
  const onScroll = () => header.classList.toggle("scrolled", window.scrollY > 8);
  onScroll();
  window.addEventListener("scroll", onScroll, { passive: true });

  /* ---- Mobile navigation ---- */
  const toggle = document.getElementById("nav-toggle");
  const links = document.getElementById("nav-links");
  if (toggle && links) {
    const use = toggle.querySelector("use");
    const setMenu = (open) => {
      links.classList.toggle("open", open);
      toggle.setAttribute("aria-expanded", String(open));
      if (use) use.setAttribute("href", open ? "#i-x" : "#i-menu");
    };
    toggle.addEventListener("click", () => setMenu(!links.classList.contains("open")));
    links.addEventListener("click", (event) => {
      if (event.target.closest("a")) setMenu(false);
    });
    document.addEventListener("keydown", (event) => {
      if (event.key === "Escape") setMenu(false);
    });
  }

  /* ---- Scroll reveal ---- */
  const revealItems = document.querySelectorAll(".reveal");
  if (reduceMotion || !("IntersectionObserver" in window)) {
    revealItems.forEach((el) => el.classList.add("is-visible"));
  } else {
    const io = new IntersectionObserver(
      (entries) => {
        entries.forEach((entry) => {
          if (!entry.isIntersecting) return;
          entry.target.classList.add("is-visible");
          io.unobserve(entry.target);
        });
      },
      { threshold: 0.12, rootMargin: "0px 0px -6% 0px" }
    );
    revealItems.forEach((el) => io.observe(el));
  }

  /* ---- Cursor spotlight on cards ---- */
  if (!reduceMotion) {
    const cards = document.querySelectorAll(".feature, [data-spotlight]");
    cards.forEach((card) => {
      card.addEventListener("pointermove", (event) => {
        const rect = card.getBoundingClientRect();
        card.style.setProperty("--mx", `${((event.clientX - rect.left) / rect.width) * 100}%`);
        card.style.setProperty("--my", `${((event.clientY - rect.top) / rect.height) * 100}%`);
      });
    });
  }

  /* ---- Hero tilt ---- */
  const stage = document.querySelector(".hero-stage");
  const windowEl = stage && stage.querySelector(".app-window");
  if (stage && windowEl && !reduceMotion) {
    const reset = () => {
      windowEl.style.transform = "";
    };
    stage.addEventListener("pointermove", (event) => {
      const rect = stage.getBoundingClientRect();
      const x = (event.clientX - rect.left) / rect.width - 0.5;
      const y = (event.clientY - rect.top) / rect.height - 0.5;
      windowEl.style.transform = `rotateY(${x * 9}deg) rotateX(${-y * 7}deg)`;
    });
    stage.addEventListener("pointerleave", reset);
  }

  /* ---- Live session timer in the mock window ---- */
  const clock = document.querySelector("[data-timer]");
  if (clock && !reduceMotion) {
    let seconds = 42 * 60 + 18;
    const pad = (n) => String(n).padStart(2, "0");
    setInterval(() => {
      seconds += 1;
      const h = Math.floor(seconds / 3600);
      const m = Math.floor((seconds % 3600) / 60);
      const s = seconds % 60;
      clock.textContent = `${pad(h)}:${pad(m)}:${pad(s)}`;
    }, 1000);
  }

  /* ---- Price count-up ---- */
  const amount = document.querySelector("[data-count]");
  if (amount) {
    if (reduceMotion || !("IntersectionObserver" in window)) {
      amount.textContent = amount.dataset.count;
    } else {
      const target = Number(amount.dataset.count) || 0;
      let played = false;
      const counter = new IntersectionObserver(
        (entries) => {
          if (!entries.some((entry) => entry.isIntersecting) || played) return;
          played = true;
          const start = performance.now();
          const duration = 900;
          const tick = (now) => {
            const progress = Math.min((now - start) / duration, 1);
            const eased = 1 - Math.pow(1 - progress, 3);
            amount.textContent = String(Math.round(eased * target));
            if (progress < 1) requestAnimationFrame(tick);
          };
          requestAnimationFrame(tick);
          counter.disconnect();
        },
        { threshold: 0.5 }
      );
      counter.observe(amount);
    }
  }

  /* ---- Accordion: one FAQ open at a time ---- */
  const faqs = document.querySelectorAll(".faq-item");
  faqs.forEach((item) => {
    item.addEventListener("toggle", () => {
      if (!item.open) return;
      faqs.forEach((other) => {
        if (other !== item) other.open = false;
      });
    });
  });

  /* ---- Footer year ---- */
  const year = document.getElementById("year");
  if (year) year.textContent = String(new Date().getFullYear());
})();
