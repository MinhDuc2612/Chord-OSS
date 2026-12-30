// Chord Channels Page — OpenClaw-style setup UX with QR code support
'use strict';

function channelsPage() {
  return {
    allChannels: [],
    searchQuery: '',
    setupModal: null,
    configuring: false,
    testing: {},
    formValues: {},
    showAdvanced: false,
    showBusinessApi: false,
    loading: true,
    loadError: '',
    pollTimer: null,

    // Setup flow step tracking
    setupStep: 1, // 1=Configure, 2=Verify, 3=Ready
    testPassed: false,

    // WhatsApp QR state
    qr: {
      loading: false,
      available: false,
      dataUrl: '',
      sessionId: '',
      message: '',
      help: '',
      connected: false,
      expired: false,
      error: ''
    },
    qrPollTimer: null,

    // Services that an agent can work in (GitHub, Notion, ...)
    services: [],
    service: null,
    serviceKeys: {},
    serviceBusy: false,
    serviceError: '',
    showAllChats: false,

    match(a) {
      return ((a.display_name || '') + ' ' + a.name).toLowerCase().indexOf(this.searchQuery.toLowerCase().trim()) !== -1;
    },
    get connectedApps() {
      var self = this;
      var chats = this.allChannels.filter(function(c) { return c.configured; });
      var services = this.services.filter(function(s) { return s.installed; });
      return chats.concat(services).filter(function(a) { return self.match(a); });
    },
    get openChats() {
      var self = this;
      var popular = ['telegram', 'whatsapp', 'discord', 'slack', 'signal', 'email', 'teams', 'messenger'];
      return this.allChannels.filter(function(c) {
        if (c.configured || !self.match(c)) return false;
        return self.searchQuery || self.showAllChats || popular.indexOf(c.name) !== -1;
      });
    },
    get openServices() {
      var self = this;
      return this.services.filter(function(s) { return !s.installed && self.match(s); });
    },
    appState(a) {
      if (a.service) {
        if (a.status === 'ready') return { text: 'Connected', cls: 'state-on' };
        return { text: 'Does not connect', cls: 'state-bad' };
      }
      return a.has_token ? { text: 'Connected', cls: 'state-on' } : { text: 'Key is missing', cls: 'state-warn' };
    },

    async loadServices() {
      var all = (await OpenFangAPI.get('/api/integrations/available')).integrations || [];
      var on = {};
      ((await OpenFangAPI.get('/api/integrations')).installed || []).forEach(function(s) { on[s.id] = s.status; });
      this.services = all.map(function(s) {
        s.service = true;
        s.key = 'service-' + s.id;
        s.status = on[s.id];
        return s;
      });
    },
    openService(s) {
      this.service = s;
      this.serviceKeys = {};
      this.serviceError = '';
    },
    async connectService() {
      var s = this.service, keys = this.serviceKeys;
      var missing = s.required_env.filter(function(f) { return !f.has_value && !(keys[f.name] || '').trim(); });
      if (missing.length) { this.serviceError = 'Fill in: ' + missing[0].label; return; }
      this.serviceBusy = true;
      this.serviceError = '';
      try {
        var hasKeys = Object.keys(keys).some(function(k) { return keys[k].trim(); });
        var r = s.installed && !hasKeys
          ? await OpenFangAPI.post('/api/integrations/' + s.id + '/reconnect', {})
          : await OpenFangAPI.post('/api/integrations/add', { id: s.id, keys: keys });
        if (r.connected || r.status === 'connected') {
          OpenFangToast.success(s.name + ' is connected');
          this.service = null;
        } else {
          this.serviceError = s.name + ' is saved, but it does not connect: ' + (r.error || 'no answer');
        }
      } catch(e) { this.serviceError = e.message; }
      this.serviceBusy = false;
      try { await this.loadServices(); } catch(e) { OpenFangToast.error(e.message); }
      if (this.service) this.service = this.services.find(function(x) { return x.id === s.id; });
    },
    removeService() {
      var self = this, s = this.service;
      OpenFangToast.confirm('Remove ' + s.name + '?', 'Agents can not use it any more. You can connect it again later.', async function() {
        try {
          await OpenFangAPI.del('/api/integrations/' + s.id);
          self.service = null;
          await self.loadServices();
          OpenFangToast.success(s.name + ' is removed');
        } catch(e) { OpenFangToast.error(e.message); }
      });
    },

    basicFields() {
      if (!this.setupModal || !this.setupModal.fields) return [];
      return this.setupModal.fields.filter(function(f) { return !f.advanced; });
    },

    advancedFields() {
      if (!this.setupModal || !this.setupModal.fields) return [];
      return this.setupModal.fields.filter(function(f) { return f.advanced; });
    },

    hasAdvanced() {
      return this.advancedFields().length > 0;
    },

    isQrChannel() {
      return this.setupModal && this.setupModal.setup_type === 'qr';
    },

    async loadChannels() {
      this.loading = true;
      this.loadError = '';
      try {
        var data = await OpenFangAPI.get('/api/channels');
        this.allChannels = (data.channels || []).map(function(ch) {
          ch.connected = ch.configured && ch.has_token;
          ch.key = 'chat-' + ch.name;
          return ch;
        });
        await this.loadServices();
      } catch(e) {
        this.loadError = e.message || 'Could not load the apps.';
      }
      this.loading = false;
      this.startPolling();
    },

    async loadData() { return this.loadChannels(); },

    startPolling() {
      var self = this;
      if (this.pollTimer) clearInterval(this.pollTimer);
      this.pollTimer = setInterval(function() { self.refreshStatus(); }, 15000);
    },

    async refreshStatus() {
      try {
        var data = await OpenFangAPI.get('/api/channels');
        var byName = {};
        (data.channels || []).forEach(function(ch) { byName[ch.name] = ch; });
        this.allChannels.forEach(function(c) {
          var fresh = byName[c.name];
          if (fresh) {
            c.configured = fresh.configured;
            c.has_token = fresh.has_token;
            c.connected = fresh.configured && fresh.has_token;
            c.fields = fresh.fields;
          }
        });
      } catch(e) { console.warn('Channel refresh failed:', e.message); }
    },

    openSetup(ch) {
      this.setupModal = ch;
      // Pre-populate form values from saved config (non-secret fields).
      var vals = {};
      if (ch.fields) {
        ch.fields.forEach(function(f) {
          if (f.value !== undefined && f.value !== null && f.type !== 'secret') {
            vals[f.key] = String(f.value);
          }
        });
      }
      this.formValues = vals;
      this.showAdvanced = false;
      this.showBusinessApi = false;
      this.setupStep = ch.configured ? 3 : 1;
      this.testPassed = !!ch.configured;
      this.resetQR();
      // Auto-start QR flow for QR-type channels
      if (ch.setup_type === 'qr') {
        this.startQR();
      }
    },

    // ── QR Code Flow (WhatsApp Web style) ──────────────────────────

    resetQR() {
      this.qr = {
        loading: false, available: false, dataUrl: '', sessionId: '',
        message: '', help: '', connected: false, expired: false, error: ''
      };
      if (this.qrPollTimer) { clearInterval(this.qrPollTimer); this.qrPollTimer = null; }
    },

    async startQR() {
      this.qr.loading = true;
      this.qr.error = '';
      this.qr.connected = false;
      this.qr.expired = false;
      try {
        var result = await OpenFangAPI.post('/api/channels/whatsapp/qr/start', {});
        this.qr.available = result.available || false;
        this.qr.dataUrl = result.qr_data_url || '';
        this.qr.sessionId = result.session_id || '';
        this.qr.message = result.message || '';
        this.qr.help = result.help || '';
        this.qr.connected = result.connected || false;
        if (this.qr.available && this.qr.dataUrl && !this.qr.connected) {
          this.pollQR();
        }
        if (this.qr.connected) {
          OpenFangToast.success('WhatsApp is connected');
          await this.refreshStatus();
        }
      } catch(e) {
        this.qr.error = e.message || 'Could not start QR login';
      }
      this.qr.loading = false;
    },

    pollQR() {
      var self = this;
      if (this.qrPollTimer) clearInterval(this.qrPollTimer);
      this.qrPollTimer = setInterval(async function() {
        try {
          var result = await OpenFangAPI.get('/api/channels/whatsapp/qr/status?session_id=' + encodeURIComponent(self.qr.sessionId));
          if (result.connected) {
            clearInterval(self.qrPollTimer);
            self.qrPollTimer = null;
            self.qr.connected = true;
            self.qr.message = result.message || 'Connected!';
            OpenFangToast.success('WhatsApp is connected');
            await self.refreshStatus();
          } else if (result.expired) {
            clearInterval(self.qrPollTimer);
            self.qrPollTimer = null;
            self.qr.expired = true;
            self.qr.message = 'This code is too old. Make a new one.';
          } else {
            self.qr.message = result.message || 'Scan the code with your phone.';
          }
        } catch(e) { /* silent retry */ }
      }, 3000);
    },

    // ── Standard Form Flow ─────────────────────────────────────────

    async saveChannel() {
      if (!this.setupModal) return;
      var name = this.setupModal.name;
      this.configuring = true;
      try {
        await OpenFangAPI.post('/api/channels/' + name + '/configure', {
          fields: this.formValues
        });
        this.setupStep = 2;
        // Auto-test after save
        try {
          var testResult = await OpenFangAPI.post('/api/channels/' + name + '/test', {});
          if (testResult.status === 'ok') {
            this.testPassed = true;
            this.setupStep = 3;
            OpenFangToast.success(this.setupModal.display_name + ' is connected');
          } else {
            OpenFangToast.success(this.setupModal.display_name + ' saved. ' + (testResult.message || ''));
          }
        } catch(te) {
          OpenFangToast.success(this.setupModal.display_name + ' is saved, but not tested yet');
        }
        await this.refreshStatus();
      } catch(e) {
        OpenFangToast.error('Failed: ' + (e.message || 'Unknown error'));
      }
      this.configuring = false;
    },

    async removeChannel() {
      if (!this.setupModal) return;
      var name = this.setupModal.name;
      var displayName = this.setupModal.display_name;
      var self = this;
      OpenFangToast.confirm('Remove ' + displayName + '?', 'Chord stops to read and send messages there.', async function() {
        try {
          await OpenFangAPI.delete('/api/channels/' + name + '/configure');
          OpenFangToast.success(displayName + ' is removed');
          await self.refreshStatus();
          self.setupModal = null;
        } catch(e) {
          OpenFangToast.error('Failed: ' + (e.message || 'Unknown error'));
        }
      });
    },

    async testChannel() {
      if (!this.setupModal) return;
      var name = this.setupModal.name;
      this.testing[name] = true;
      try {
        var result = await OpenFangAPI.post('/api/channels/' + name + '/test', {});
        if (result.status === 'ok') {
          this.testPassed = true;
          this.setupStep = 3;
          OpenFangToast.success(result.message);
        } else {
          OpenFangToast.error(result.message);
        }
      } catch(e) {
        OpenFangToast.error('Test failed: ' + (e.message || 'Unknown error'));
      }
      this.testing[name] = false;
    },

    async copyConfig(ch) {
      var tpl = ch ? ch.config_template : (this.setupModal ? this.setupModal.config_template : '');
      if (!tpl) return;
      try {
        await navigator.clipboard.writeText(tpl);
        OpenFangToast.success('Copied to clipboard');
      } catch(e) {
        OpenFangToast.error('Copy failed');
      }
    },

    destroy() {
      if (this.pollTimer) { clearInterval(this.pollTimer); this.pollTimer = null; }
      if (this.qrPollTimer) { clearInterval(this.qrPollTimer); this.qrPollTimer = null; }
    }
  };
}
