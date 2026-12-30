// The user's own things: finished work, goals, instructions, rules, sign-ins
'use strict';

function deskPage() {
  return {
    desk: { made: [], goals: [], rules: [], logins: [], instructions: '' },
    loading: true, error: '', instructions: '', goal: '', preview: null,
    rule: { tool: 'shell_exec', text: '', effect: 'ask' },
    login: { site: '', username: '', password: '' },

    async load() {
      try {
        var next = await OpenFangAPI.get('/api/desk');
        // Keep text that is typed but not saved yet.
        if (this.instructions === this.desk.instructions) this.instructions = next.instructions;
        this.desk = next;
        this.error = '';
      } catch(e) { this.error = e.message || 'Could not load.'; }
      this.loading = false;
    },

    async act(call, done) {
      try {
        await call;
        if (done) OpenFangToast.success(done);
        await this.load();
        return true;
      } catch(e) { OpenFangToast.error(e.message); return false; }
    },

    saveInstructions() {
      return this.act(OpenFangAPI.put('/api/desk/instructions', { text: this.instructions }), 'Every agent follows this from the next message');
    },
    async addGoal() {
      if (await this.act(OpenFangAPI.post('/api/desk/goals', { text: this.goal }), 'Goal added')) this.goal = '';
    },
    setDone(g) { return this.act(OpenFangAPI.put('/api/desk/goals/' + g.id, { done: !g.done })); },
    async addRule() {
      if (await this.act(OpenFangAPI.post('/api/desk/rules', this.rule), 'Rule added')) this.rule.text = '';
    },
    async addLogin() {
      if (await this.act(OpenFangAPI.post('/api/desk/logins', this.login), 'Sign-in saved')) this.login = { site: '', username: '', password: '' };
    },
    remove(kind, id) { return this.act(OpenFangAPI.del('/api/desk/' + kind + '/' + id), 'Removed'); },

    async look(m) {
      if (this.preview && this.preview.path === m.path) { this.preview = null; return; }
      try {
        this.preview = { path: m.path, text: (await OpenFangAPI.post('/api/library/preview', { path: m.path })).result };
      } catch(e) { OpenFangToast.error(e.message); }
    },
    reveal(m) { return this.act(OpenFangAPI.post('/api/library/reveal', { path: m.path })); },
    fileName(p) { return p.split('/').pop(); },
    when(t) { return new Date(t).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' }); }
  };
}

// What an agent remembers from conversations
function notesPanel() {
  return {
    notes: [], editing: null, text: '',
    async load(agent) {
      this.notes = [];
      if (!agent) return;
      try { this.notes = (await OpenFangAPI.get('/api/memory/agents/' + agent + '/notes')).notes; }
      catch(e) { OpenFangToast.error(e.message); }
    },
    async save(agent, n) {
      try {
        await OpenFangAPI.put('/api/memory/notes/' + n.id, { text: this.text });
        this.editing = null;
        await this.load(agent);
      } catch(e) { OpenFangToast.error(e.message); }
    },
    async forget(agent, n) {
      try { await OpenFangAPI.del('/api/memory/notes/' + n.id); await this.load(agent); }
      catch(e) { OpenFangToast.error(e.message); }
    }
  };
}

async function stopEverything() {
  try {
    var n = (await OpenFangAPI.post('/api/stop', {})).stopped;
    OpenFangToast.success(n ? 'Everything is stopped' : 'Nothing was running');
  } catch(e) { OpenFangToast.error(e.message); }
}
