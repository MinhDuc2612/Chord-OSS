// Chord UAS Page — see and steer the chats of UAS on this computer
'use strict';

// One change from the live stream of UAS. The same rules as UAS uses itself.
function uasApply(chat, e) {
  if (e.type === 'snapshot') return e.chat;
  if (!chat) return chat;
  var turn = e.turnId && chat.turns.find(function(t) { return t.id === e.turnId; });
  switch (e.type) {
    case 'chat.updated': Object.assign(chat, e.chat); break;
    case 'turn.started': chat.turns.push(e.turn); break;
    case 'text.delta':
      if (!turn) break;
      var last = turn.items[turn.items.length - 1];
      if (last && last.type === 'text') last.text += e.text;
      else turn.items.push({ type: 'text', text: e.text });
      break;
    case 'tool.started':
      if (turn) turn.items.push({ type: 'tool', id: e.id, name: e.name, target: e.target });
      break;
    case 'tool.finished':
      var tool = turn && turn.items.find(function(i) { return i.type === 'tool' && i.id === e.id; });
      if (tool) { tool.ok = e.ok; tool.output = e.output; }
      break;
    case 'file.changed': if (turn) turn.items.push({ type: 'change', change: e.change }); break;
    case 'approval.requested': chat.approvals.push(e.approval); break;
    case 'approval.resolved':
      chat.approvals = chat.approvals.filter(function(a) { return a.id !== e.id; });
      break;
    case 'turn.done':
    case 'turn.error':
      chat.turns = chat.turns.map(function(t) { return t.id === e.turn.id ? e.turn : t; });
      break;
  }
  return chat;
}

function uasPage() {
  return {
    link: null,      // { on, installed, running }
    chats: [],
    chat: null,
    loading: true,
    loadError: '',
    busy: false,
    text: '',
    folder: '~',
    adding: false,
    lost: false,
    models: null,    // { lends, count, plans }
    signing: null,   // { id, url, code }
    _timer: null,
    _stream: null,

    async init() {
      await this.load();
      this.loadModels();
      var self = this;
      this._timer = setInterval(function() { if (!self.chat) self.load(); }, 5000);
    },

    destroy() {
      clearInterval(this._timer);
      this.signing = null;
      this.close();
    },

    async load() {
      try {
        this.link = await OpenFangAPI.get('/api/uas');
        if (this.link.running) {
          var all = (await OpenFangAPI.get('/api/uas/chats')).chats || [];
          // The helpers of a chat are part of that chat.
          this.chats = all.filter(function(c) { return !c.parent; });
        }
        this.loadError = '';
      } catch(e) {
        this.loadError = e.message || 'Could not load the chats of UAS.';
      }
      this.loading = false;
    },

    // Run one action, show its error, and stop double clicks.
    async act(work) {
      if (this.busy) return;
      this.busy = true;
      try { await work.call(this); } catch(e) { OpenFangToast.error(e.message); }
      this.busy = false;
    },

    turn(on) {
      return this.act(async function() {
        this.link = await OpenFangAPI.post('/api/uas', { on: on });
        this.models = null;
        if (!on) this.close();
        await this.load();
        this.loadModels();
      });
    },

    start() {
      return this.act(async function() {
        this.link = await OpenFangAPI.post('/api/uas/start', {});
        await this.load();
        this.loadModels();
      });
    },

    async loadModels() {
      if (!this.link || !this.link.running) return;
      try { this.models = await OpenFangAPI.get('/api/uas/models'); } catch(e) { this.models = null; }
    },

    planText(p) {
      if (this.signing && this.signing.id === p.id) return 'Sign in on the page of the plan. Chord waits here.';
      if (p.signedIn) return p.on ? 'You are signed in. Its models are in the list.' : 'You are signed in. It is not in use yet.';
      return p.terminal ? 'To sign in, run this in a terminal: uas auth login ' + p.id : 'Use the plan that you pay for. No key needed.';
    },

    // UAS does the sign-in and keeps it. Chord shows the page to open, then waits.
    signIn(p) {
      return this.act(async function() {
        this.signing = { id: p.id };
        try {
          var s = await OpenFangAPI.post('/api/uas/plans/' + p.id, { do: 'sign-in' });
          while (s.state === 'pending' && this.signing) {
            var url = s.verificationUrl || '';
            this.signing = { id: p.id, url: url.indexOf('https://') === 0 ? url : '', code: s.userCode || '' };
            await new Promise(function(go) { setTimeout(go, 2000); });
            if (this.signing) s = await OpenFangAPI.get('/api/uas/plans/' + p.id);
          }
          if (s.state === 'signed-in') await OpenFangAPI.post('/api/uas/plans/' + p.id, { do: 'use' });
          else if (this.signing) throw new Error(s.error || 'The sign-in did not finish. Try again.');
        } finally {
          this.signing = null;
        }
        await this.loadModels();
      });
    },

    usePlan(p) {
      return this.act(async function() {
        await OpenFangAPI.post('/api/uas/plans/' + p.id, { do: 'use' });
        await this.loadModels();
      });
    },

    create() {
      return this.act(async function() {
        var made = await OpenFangAPI.post('/api/uas/chats', { folder: this.folder });
        this.adding = false;
        this.open(made.chat.id);
      });
    },

    open(id) {
      this.close();
      var self = this;
      var token = OpenFangAPI.getToken();
      var stream = new EventSource('/api/uas/chats/' + id + '/stream' + (token ? '?token=' + encodeURIComponent(token) : ''));
      this._stream = stream;
      stream.onmessage = function(m) {
        self.lost = false;
        self.chat = uasApply(self.chat, JSON.parse(m.data));
        self.toEnd();
      };
      // The browser tries again by itself, and then gets the whole chat.
      stream.onerror = function() {
        if (self._stream !== stream) return;
        if (self.chat) self.lost = true;
        else { self.close(); OpenFangToast.error('This chat did not open. Try again.'); }
      };
    },

    close() {
      if (this._stream) this._stream.close();
      this._stream = null;
      this.chat = null;
      this.lost = false;
      this.text = '';
    },

    back() {
      this.close();
      this.load();
    },

    // Follow new text, but not when the person reads higher up.
    toEnd() {
      var box = this.$refs.turns;
      var near = !box || box.scrollHeight - box.scrollTop - box.clientHeight < 120;
      if (near) this.$nextTick(() => { if (this.$refs.turns) this.$refs.turns.scrollTop = this.$refs.turns.scrollHeight; });
    },

    send() {
      var text = this.text.trim();
      if (!text) return;
      return this.act(async function() {
        await OpenFangAPI.post('/api/uas/chats/' + this.chat.id + '/messages', { text: text });
        this.text = '';
      });
    },

    answer(a, decision) {
      return this.act(async function() {
        await OpenFangAPI.post('/api/uas/chats/' + this.chat.id + '/approvals', { id: a.id, decision: decision });
      });
    },

    stop() {
      return this.act(async function() {
        await OpenFangAPI.post('/api/uas/chats/' + this.chat.id + '/stop', {});
      });
    },

    stateText(c) {
      return { working: 'Works', waiting: 'Needs your answer', idle: 'Ready' }[c.state] || c.state;
    },
    stateClass(c) {
      return { working: 'state-on', waiting: 'state-warn' }[c.state] || '';
    },
    shortFolder(path) {
      return (path || '').replace(/^\/(Users|home)\/[^/]+/, '~');
    },
    problem(t) {
      var p = t.problem;
      return !p ? '' : typeof p === 'string' ? p : (p.text || p.message || p.detail || p.key || 'This did not work.');
    }
  };
}
