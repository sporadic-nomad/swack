<script lang="ts">
  import { onMount } from "svelte";

  type Channel = {
    name: string;
    unread?: number;
    active?: boolean;
  };

  type Message = {
    author: string;
    initials: string;
    color: string;
    time: string;
    text: string;
    reactions?: { emoji: string; count: number }[];
  };

  const channels: Channel[] = [
    { name: "team-chat", active: true },
    { name: "project-alpha", unread: 3 },
    { name: "random" },
    { name: "design-inspiration" }
  ];

  const people = [
    { name: "Esther Howard", initials: "EH", color: "#f2b25f", status: "online" },
    { name: "Cody Fisher", initials: "CF", color: "#a77af4", status: "online" },
    { name: "Bessie Cooper", initials: "BC", color: "#f3847e", status: "away" },
    { name: "Jerome Bell", initials: "JB", color: "#70b6c4", status: "online" },
    { name: "Jenny Wilson", initials: "JW", color: "#dc82aa", status: "offline" },
    { name: "Wade Warren", initials: "WW", color: "#89a971", status: "offline" }
  ];

  let activeChannel = $state("team-chat");
  let draft = $state("");
  let showMembers = $state(true);
  let messages = $state<Message[]>([
    {
      author: "Esther Howard",
      initials: "EH",
      color: "#f2b25f",
      time: "9:41 AM",
      text: "Good morning, team! ☀️ I hope everyone had a restful weekend."
    },
    {
      author: "Cody Fisher",
      initials: "CF",
      color: "#a77af4",
      time: "9:43 AM",
      text: "Morning! I did. I spent most of it outside, which was exactly what I needed. How about you all?",
      reactions: [{ emoji: "🙌", count: 2 }]
    },
    {
      author: "Bessie Cooper",
      initials: "BC",
      color: "#f3847e",
      time: "9:45 AM",
      text: "Same here! Ready to get back into things. What's on the agenda for today?"
    },
    {
      author: "You",
      initials: "YO",
      color: "#3d76ef",
      time: "9:47 AM",
      text: "I’d love to wrap up the onboarding flow and get a quick round of feedback before lunch."
    }
  ]);

  function sendMessage() {
    const text = draft.trim();
    if (!text) return;

    messages = [...messages, {
      author: "You",
      initials: "YO",
      color: "#3d76ef",
      time: new Intl.DateTimeFormat("en", { hour: "numeric", minute: "2-digit" }).format(new Date()),
      text
    }];
    draft = "";
  }

  function handleKeydown(event: KeyboardEvent) {
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      sendMessage();
    }
  }

  onMount(() => {
    if (window.matchMedia("(max-width: 680px)").matches) showMembers = false;
  });
</script>

<svelte:head>
  <title>Swack — Team chat</title>
  <meta name="description" content="A calm place for your team to talk." />
</svelte:head>

<main class="app-shell">
  <aside class="sidebar" aria-label="Workspace navigation">
    <div class="workspace-heading">
      <button class="workspace-button" aria-label="Open workspace menu">
        <span class="workspace-mark">S</span>
        <span>Swack</span>
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
      </button>
      <button class="new-message" aria-label="New message">
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 20h9" /><path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L8 18l-4 1 1-4Z" /></svg>
      </button>
    </div>

    <nav class="primary-nav" aria-label="Primary navigation">
      <button class="nav-item active"><span class="nav-icon">⌂</span>Home</button>
      <button class="nav-item"><span class="nav-icon mention">@</span>Mentions <span class="badge">2</span></button>
      <button class="nav-item"><span class="nav-icon">☷</span>Threads</button>
    </nav>

    <div class="sidebar-divider"></div>

    <section class="channels-section">
      <div class="section-heading">
        <button class="section-title" aria-expanded="true">
          <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
          Channels
        </button>
        <button class="add-button" aria-label="Add channel">+</button>
      </div>
      <div class="channel-list">
        {#each channels as channel}
          <button
            class:active={activeChannel === channel.name}
            class="channel"
            onclick={() => activeChannel = channel.name}
          >
            <span class="hash">#</span>{channel.name}
            {#if channel.unread}<span class="unread">{channel.unread}</span>{/if}
          </button>
        {/each}
      </div>
    </section>

    <section class="direct-section">
      <div class="section-heading">
        <button class="section-title" aria-expanded="true">
          <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
          Direct messages
        </button>
        <button class="add-button" aria-label="Start direct message">+</button>
      </div>
      <button class="dm current">
        <span class="avatar tiny" style="--avatar: #3d76ef">YO</span>You <span class="presence online"></span>
      </button>
      {#each people.slice(0, 3) as person}
        <button class="dm">
          <span class="avatar tiny" style={`--avatar: ${person.color}`}>{person.initials}</span>{person.name}
          <span class:online={person.status === "online"} class:away={person.status === "away"} class="presence"></span>
        </button>
      {/each}
    </section>

    <div class="profile-row">
      <button class="profile-button">
        <span class="avatar profile-avatar" style="--avatar: #3d76ef">YO</span>
        <span class="profile-copy"><strong>You</strong><small>Active</small></span>
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m4 6 4 4 4-4" /></svg>
      </button>
    </div>
  </aside>

  <section class="conversation" aria-label={`Channel ${activeChannel}`}>
    <header class="channel-header">
      <div class="channel-title">
        <div><h1><span>#</span>{activeChannel}</h1><p>Team-wide chatter and announcements</p></div>
      </div>
      <div class="header-actions">
        <button class="member-stack" onclick={() => showMembers = !showMembers} aria-label="Toggle member list">
          <span class="mini-avatar a1">EH</span><span class="mini-avatar a2">CF</span><span class="mini-avatar a3">BC</span>
          <span>12</span>
        </button>
        <div class="header-rule"></div>
        <button class="icon-button" aria-label="Start a call">
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M22 16.92v3a2 2 0 0 1-2.18 2 19.8 19.8 0 0 1-8.63-3.07 19.5 19.5 0 0 1-6-6A19.8 19.8 0 0 1 2.12 4.18 2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72c.12.9.33 1.78.62 2.64a2 2 0 0 1-.45 2.11L8 9.75a16 16 0 0 0 6 6l1.28-1.28a2 2 0 0 1 2.11-.45c.86.29 1.74.5 2.64.62A2 2 0 0 1 22 16.92Z" /></svg>
        </button>
        <button class="icon-button" aria-label="Channel details">
          <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 10v6"/><path d="M12 7h.01"/></svg>
        </button>
        <button class="icon-button" aria-label="More options">
          <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="5" cy="12" r="1" fill="currentColor"/><circle cx="12" cy="12" r="1" fill="currentColor"/><circle cx="19" cy="12" r="1" fill="currentColor"/></svg>
        </button>
      </div>
    </header>

    <div class="messages-area">
      <div class="welcome-block">
        <div class="channel-symbol">#</div>
        <h2>Welcome to #{activeChannel}!</h2>
        <p>This is the very beginning of the <strong>#{activeChannel}</strong> channel.</p>
      </div>
      <div class="day-divider"><span>Monday, October 23rd</span></div>

      <div class="message-list">
        {#each messages as message}
          <article class="message">
            <span class="avatar message-avatar" style={`--avatar: ${message.color}`}>{message.initials}</span>
            <div class="message-content">
              <div class="message-meta"><strong>{message.author}</strong><time>{message.time}</time></div>
              <p>{message.text}</p>
              {#if message.reactions}
                <div class="reactions">
                  {#each message.reactions as reaction}<button>{reaction.emoji} <span>{reaction.count}</span></button>{/each}
                </div>
              {/if}
            </div>
          </article>
        {/each}
      </div>
    </div>

    <div class="composer-wrap">
      <div class="composer">
        <textarea bind:value={draft} onkeydown={handleKeydown} placeholder={`Message #${activeChannel}`} aria-label={`Message ${activeChannel}`}></textarea>
        <div class="composer-toolbar">
          <div class="format-tools">
            <button aria-label="Add attachment"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14" /></svg></button>
            <span class="toolbar-line"></span>
            <button class="format-bold" aria-label="Bold">B</button>
            <button class="format-italic" aria-label="Italic">I</button>
            <button aria-label="Add link"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M10 13a5 5 0 0 0 7.07.07l2-2a5 5 0 0 0-7.07-7.07l-1.15 1.15"/><path d="M14 11a5 5 0 0 0-7.07-.07l-2 2A5 5 0 0 0 12 20l1.15-1.15"/></svg></button>
            <button aria-label="List"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01"/></svg></button>
          </div>
          <div class="send-tools">
            <button aria-label="Record audio"><svg viewBox="0 0 24 24" aria-hidden="true"><rect x="9" y="3" width="6" height="12" rx="3"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3M8 21h8"/></svg></button>
            <button aria-label="Emoji">☺</button>
            <button class="send-button" class:ready={draft.trim().length > 0} onclick={sendMessage} aria-label="Send message">
              <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m22 2-7 20-4-9-9-4Z"/><path d="M22 2 11 13"/></svg>
            </button>
          </div>
        </div>
      </div>
      <p class="compose-hint">Press <kbd>Enter</kbd> to send · <kbd>Shift + Enter</kbd> for a new line</p>
    </div>
  </section>

  {#if showMembers}
    <aside class="members-panel" aria-label="Channel members">
      <header><h2>People</h2><button onclick={() => showMembers = false} aria-label="Close people panel">×</button></header>
      <div class="member-search"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="6"/><path d="m16 16 4 4"/></svg><input placeholder="Find a person" /></div>
      <p class="members-label">IN THIS CHANNEL — 12</p>
      <div class="people-list">
        {#each people as person}
          <button class="person">
            <span class="avatar person-avatar" style={`--avatar: ${person.color}`}>{person.initials}</span>
            <span class="person-copy"><strong>{person.name}</strong><small>{person.status === "online" ? "Active now" : person.status === "away" ? "Away" : "Offline"}</small></span>
            <span class:online={person.status === "online"} class:away={person.status === "away"} class="presence"></span>
          </button>
        {/each}
      </div>
    </aside>
  {/if}
</main>

<style>
  :global(*) { box-sizing: border-box; }
  :global(html, body) { margin: 0; min-width: 320px; min-height: 100%; }
  :global(body) { color: #24232b; background: #fff; font-family: Inter, ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; font-size: 14px; -webkit-font-smoothing: antialiased; }
  button, input, textarea { font: inherit; }
  button { border: 0; cursor: pointer; }
  svg { width: 18px; height: 18px; fill: none; stroke: currentColor; stroke-linecap: round; stroke-linejoin: round; stroke-width: 1.8; }

  .app-shell { width: 100vw; min-height: 100vh; display: grid; grid-template-columns: 252px minmax(440px, 1fr) 268px; overflow: hidden; background: #fff; }

  .sidebar { position: relative; min-height: 100vh; display: flex; flex-direction: column; color: #f7f3fb; background: #3d1f4d; padding: 17px 12px 12px; }
  .workspace-heading { display: flex; align-items: center; justify-content: space-between; padding: 0 4px 17px 6px; }
  .workspace-button, .new-message { color: white; background: transparent; }
  .workspace-button { display: flex; align-items: center; gap: 9px; font-size: 17px; font-weight: 730; letter-spacing: -.02em; }
  .workspace-mark { display: grid; place-items: center; width: 25px; height: 25px; border-radius: 7px; background: #f5a425; color: #40204e; font-size: 14px; font-weight: 850; }
  .workspace-button svg { width: 15px; height: 15px; margin-left: 1px; }
  .new-message { display: grid; place-items: center; width: 30px; height: 30px; border-radius: 7px; background: rgba(255,255,255,.13); }
  .new-message:hover, .sidebar button:hover { background-color: rgba(255,255,255,.12); }
  .new-message svg { width: 16px; }

  .primary-nav { display: grid; gap: 2px; padding: 0 0 14px; }
  .nav-item, .channel, .dm { display: flex; align-items: center; gap: 9px; width: 100%; min-height: 32px; border-radius: 5px; padding: 5px 9px; color: #d7cadc; text-align: left; background: transparent; }
  .nav-item.active { color: white; background: #694076; font-weight: 650; }
  .nav-icon { width: 18px; text-align: center; color: #cbbace; font-size: 20px; line-height: 1; }
  .nav-icon.mention { font-size: 16px; font-weight: 800; }
  .badge, .unread { display: grid; place-items: center; min-width: 18px; height: 18px; margin-left: auto; padding: 0 5px; border-radius: 9px; background: #ef6a71; color: white; font-size: 10px; font-weight: 760; }
  .sidebar-divider { height: 1px; margin: 0 -12px 16px; background: rgba(255,255,255,.12); }
  .channels-section, .direct-section { padding: 0 0 12px; }
  .section-heading { display: flex; align-items: center; justify-content: space-between; padding: 0 5px 5px; }
  .section-title { display: flex; align-items: center; gap: 4px; color: #dfd3e3; background: none; font-size: 12px; font-weight: 700; }
  .section-title svg { width: 12px; height: 12px; }
  .add-button { width: 24px; height: 24px; border-radius: 4px; color: #d9cbdc; background: transparent; font-size: 20px; font-weight: 300; }
  .channel-list { display: grid; gap: 1px; }
  .channel { color: #d1c3d6; padding-left: 12px; }
  .channel.active { color: white; background: #755083; font-weight: 650; }
  .hash { color: #bba9c0; font-size: 17px; font-weight: 420; }
  .channel.active .hash { color: #fff; }
  .dm { color: #d1c3d6; padding-left: 12px; }
  .dm.current { color: #fff; font-weight: 600; }

  .avatar { position: relative; flex: none; display: inline-grid; place-items: center; border-radius: 7px; background: var(--avatar); color: white; font-size: 9px; font-weight: 750; letter-spacing: -.03em; }
  .avatar.tiny { width: 20px; height: 20px; border-radius: 5px; font-size: 7px; }
  .presence { flex: none; width: 8px; height: 8px; margin-left: auto; border: 1.5px solid #3d1f4d; border-radius: 50%; background: #8b8891; }
  .presence.online { background: #39b889; }
  .presence.away { background: #e6a938; }
  .profile-row { margin-top: auto; padding-top: 12px; border-top: 1px solid rgba(255,255,255,.12); }
  .profile-button { display: flex; align-items: center; width: 100%; padding: 6px 5px; border-radius: 7px; color: white; background: transparent; text-align: left; }
  .profile-avatar { width: 30px; height: 30px; margin-right: 9px; border-radius: 8px; font-size: 9px; }
  .profile-copy { display: grid; gap: 1px; }
  .profile-copy strong { font-size: 13px; }
  .profile-copy small { color: #c5b3cb; font-size: 11px; }
  .profile-button svg { width: 14px; height: 14px; margin-left: auto; color: #d5c7db; }

  .conversation { display: flex; min-width: 0; min-height: 100vh; flex-direction: column; }
  .channel-header { z-index: 1; display: flex; min-height: 75px; align-items: center; justify-content: space-between; padding: 0 26px 0 29px; border-bottom: 1px solid #ebe9ee; background: rgba(255,255,255,.94); }
  .channel-title h1 { display: flex; gap: 7px; align-items: center; margin: 0 0 3px; color: #25232d; font-size: 17px; font-weight: 760; letter-spacing: -.025em; }
  .channel-title h1 span { color: #6a6770; font-size: 21px; font-weight: 400; }
  .channel-title p { margin: 0; color: #77737e; font-size: 12px; }
  .header-actions { display: flex; align-items: center; gap: 10px; color: #77737d; }
  .member-stack { display: flex; align-items: center; padding: 3px 4px 3px 0; color: #68656e; background: transparent; font-size: 12px; font-weight: 650; }
  .mini-avatar { display: grid; place-items: center; width: 24px; height: 24px; margin-left: -6px; border: 2px solid #fff; border-radius: 7px; color: white; font-size: 7px; font-weight: 800; }
  .mini-avatar:first-child { margin-left: 0; }.a1 { background: #f2b25f; }.a2 { background: #a77af4; }.a3 { background: #f3847e; }
  .member-stack > span:last-child { margin-left: 5px; }
  .header-rule { width: 1px; height: 23px; margin: 0 1px; background: #ebe9ee; }
  .icon-button { display: grid; place-items: center; width: 27px; height: 27px; border-radius: 6px; color: #6f6c75; background: transparent; }
  .icon-button:hover { background: #f3f1f5; color: #403d47; }
  .icon-button svg { width: 17px; height: 17px; }

  .messages-area { flex: 1; min-height: 0; overflow-y: auto; padding: 39px 46px 25px; }
  .welcome-block { padding: 0 0 27px; }
  .channel-symbol { display: grid; place-items: center; width: 47px; height: 47px; margin-bottom: 12px; border-radius: 11px; background: #f2eef5; color: #5d5363; font-size: 31px; font-weight: 340; }
  .welcome-block h2 { margin: 0 0 5px; color: #272530; font-size: 22px; letter-spacing: -.035em; }
  .welcome-block p { margin: 0; color: #77737f; font-size: 13px; }
  .welcome-block strong { color: #4d4852; }
  .day-divider { display: flex; align-items: center; gap: 12px; margin: 0 -46px 19px; color: #85818a; font-size: 11px; font-weight: 650; }
  .day-divider::before, .day-divider::after { flex: 1; height: 1px; content: ""; background: #eeecf0; }
  .message-list { display: grid; gap: 18px; }
  .message { display: flex; gap: 11px; }
  .message-avatar { width: 34px; height: 34px; margin-top: 1px; border-radius: 8px; font-size: 9px; }
  .message-content { min-width: 0; padding-top: 1px; }
  .message-meta { display: flex; align-items: baseline; gap: 7px; margin-bottom: 3px; }
  .message-meta strong { color: #312e39; font-size: 13px; font-weight: 750; }
  .message-meta time { color: #99959f; font-size: 10px; }
  .message-content p { max-width: 710px; margin: 0; color: #4d4953; font-size: 13px; line-height: 1.48; }
  .reactions { display: flex; gap: 5px; margin-top: 7px; }
  .reactions button { display: flex; align-items: center; gap: 4px; padding: 3px 7px; border: 1px solid #e7e3ea; border-radius: 5px; background: #faf9fb; color: #6c6873; font-size: 11px; }
  .reactions button:hover { background: #f2eff5; }

  .composer-wrap { padding: 9px 37px 14px; }
  .composer { overflow: hidden; border: 1px solid #dcd8e0; border-radius: 8px; box-shadow: 0 1px 2px rgba(25,15,32,.03); transition: border-color .15s, box-shadow .15s; }
  .composer:focus-within { border-color: #7d608d; box-shadow: 0 0 0 2px rgba(111,72,135,.1); }
  textarea { display: block; width: 100%; height: 56px; resize: none; border: 0; outline: none; padding: 14px 15px 6px; color: #37333c; background: #fff; font-size: 13px; }
  textarea::placeholder { color: #95919a; }
  .composer-toolbar { display: flex; align-items: center; justify-content: space-between; height: 38px; padding: 0 6px 4px 8px; }
  .format-tools, .send-tools { display: flex; align-items: center; gap: 1px; }
  .composer-toolbar button { display: grid; place-items: center; width: 28px; height: 28px; border-radius: 4px; color: #74717a; background: transparent; }
  .composer-toolbar button:hover { background: #f1eff3; color: #46424d; }
  .composer-toolbar svg { width: 16px; height: 16px; }
  .toolbar-line { width: 1px; height: 17px; margin: 0 4px; background: #e2dfe5; }
  .format-bold { font-family: Georgia, serif; font-size: 16px; font-weight: 800; }.format-italic { font-family: Georgia, serif; font-size: 16px; font-style: italic; font-weight: 700; }
  .send-tools { gap: 3px; }.send-tools > button:nth-child(2) { font-size: 20px; line-height: 1; }
  .send-button { margin-left: 3px; color: #b4b0b8 !important; background: #f1eff3 !important; }.send-button.ready { color: white !important; background: #4a895c !important; }.send-button.ready:hover { background: #39764c !important; }
  .send-button svg { fill: currentColor; stroke: white; stroke-width: 1.4; }
  .compose-hint { margin: 7px 0 0 2px; color: #a09ba5; font-size: 10px; } kbd { padding: 1px 3px; border: 1px solid #dfdbe2; border-radius: 3px; background: #faf9fb; font-family: inherit; font-size: 9px; }

  .members-panel { min-height: 100vh; border-left: 1px solid #ebe9ee; background: #fff; padding: 23px 17px; }
  .members-panel header { display: flex; align-items: center; justify-content: space-between; margin: 0 5px 22px; }.members-panel h2 { margin: 0; font-size: 15px; letter-spacing: -.01em; }.members-panel header button { width: 23px; height: 23px; color: #79757e; background: transparent; font-size: 23px; font-weight: 300; line-height: 20px; }.members-panel header button:hover { color: #292630; }
  .member-search { display: flex; align-items: center; gap: 7px; height: 34px; padding: 0 9px; border: 1px solid #dedbe2; border-radius: 6px; color: #94909a; }.member-search svg { width: 15px; height: 15px; }.member-search input { width: 100%; border: 0; outline: 0; color: #49454f; font-size: 12px; }.member-search input::placeholder { color: #a29ea6; }
  .members-label { margin: 25px 5px 10px; color: #98949d; font-size: 10px; font-weight: 750; letter-spacing: .04em; }.people-list { display: grid; gap: 3px; }.person { display: flex; align-items: center; width: 100%; min-height: 44px; padding: 5px; border-radius: 6px; background: transparent; text-align: left; }.person:hover { background: #f7f5f8; }.person-avatar { width: 31px; height: 31px; margin-right: 9px; font-size: 8px; }.person-copy { display: grid; gap: 2px; }.person-copy strong { color: #3a3740; font-size: 12px; font-weight: 700; }.person-copy small { color: #98949d; font-size: 10px; }.person .presence { border-color: #fff; }.person:hover .presence { border-color: #f7f5f8; }

  @media (max-width: 1000px) { .app-shell { grid-template-columns: 225px minmax(0, 1fr); }.members-panel { position: absolute; z-index: 4; right: 0; top: 0; width: 268px; box-shadow: -8px 0 28px rgba(33,20,42,.12); }.messages-area { padding-right: 34px; padding-left: 34px; }.day-divider { margin-right: -34px; margin-left: -34px; } }
  @media (max-width: 680px) { .app-shell { grid-template-columns: 64px minmax(0, 1fr); }.sidebar { padding: 15px 8px; }.workspace-heading { justify-content: center; padding: 0 0 17px; }.workspace-button > span:not(.workspace-mark), .workspace-button svg, .new-message, .nav-item { display: none; }.primary-nav { display: block; }.sidebar-divider { margin: 0 -8px 16px; }.section-heading { justify-content: center; padding: 0 0 6px; }.section-title { font-size: 0; }.section-title svg { width: 15px; height: 15px; }.add-button { display: none; }.channel, .dm { justify-content: center; padding: 5px; font-size: 0; }.channel .hash { font-size: 20px; }.unread, .presence { display: none; }.direct-section { padding-top: 4px; }.profile-row { padding-top: 9px; }.profile-button { justify-content: center; padding: 6px 0; }.profile-copy, .profile-button svg { display: none; }.channel-header { min-height: 68px; padding: 0 17px; }.channel-title p, .header-rule, .icon-button:nth-of-type(n+2) { display: none; }.channel-title h1 { font-size: 15px; }.messages-area { padding: 30px 19px 15px; }.day-divider { margin: 0 -19px 19px; }.welcome-block h2 { font-size: 19px; }.composer-wrap { padding: 8px 14px 12px; }.format-tools button:nth-of-type(n+3), .toolbar-line { display: none; }.member-stack .mini-avatar:not(:first-child) { display: none; }.members-panel { position: fixed; width: calc(100vw - 64px); } }
</style>
