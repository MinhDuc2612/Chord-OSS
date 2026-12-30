// Chord Approvals Page — Execution approval queue for sensitive agent actions
'use strict';

function approvalsPage() {
  return {
    approvals: [],
    always: [],
    loading: true,
    loadError: '',
    refreshTimer: null,

    init() {
      var self = this;
      this.loadData();
      this.refreshTimer = setInterval(function() {
        self.loadData();
      }, 5000);
    },

    destroy() {
      if (this.refreshTimer) {
        clearInterval(this.refreshTimer);
        this.refreshTimer = null;
      }
    },

    get pending() { return this.approvals.filter(function(a) { return a.status === 'pending'; }); },
    get answered() { return this.approvals.filter(function(a) { return a.status !== 'pending'; }); },

    async loadData() {
      this.loading = this.approvals.length === 0;
      this.loadError = '';
      try {
        var data = await OpenFangAPI.get('/api/approvals');
        this.approvals = data.approvals || [];
        this.always = (await OpenFangAPI.get('/api/approvals/always')).always || [];
      } catch(e) {
        this.loadError = e.message || 'Could not load approvals.';
      }
      this.loading = false;
    },

    async approve(id) {
      try {
        await OpenFangAPI.post('/api/approvals/' + id + '/approve', {});
        Alpine.store('app').refreshApprovals();
        OpenFangToast.success('Allowed');
        await this.loadData();
      } catch(e) {
        OpenFangToast.error(e.message);
      }
    },

    async alwaysAllow(id) {
      try {
        await OpenFangAPI.post('/api/approvals/' + id + '/always', {});
        Alpine.store('app').refreshApprovals();
        OpenFangToast.success('This exact action is now always allowed');
        await this.loadData();
      } catch(e) {
        OpenFangToast.error(e.message);
      }
    },

    async forget(rule) {
      try {
        await OpenFangAPI.post('/api/approvals/always/forget', rule);
        OpenFangToast.success('Chord will ask again');
        await this.loadData();
      } catch(e) {
        OpenFangToast.error(e.message);
      }
    },

    async reject(id) {
      try {
        await OpenFangAPI.post('/api/approvals/' + id + '/reject', {});
        Alpine.store('app').refreshApprovals();
        OpenFangToast.success('Not allowed. The agent knows.');
        await this.loadData();
      } catch(e) {
        OpenFangToast.error(e.message);
      }
    },

    timeAgo(dateStr) {
      if (!dateStr) return '';
      var d = new Date(dateStr);
      var secs = Math.floor((Date.now() - d.getTime()) / 1000);
      if (secs < 60) return secs + 's ago';
      if (secs < 3600) return Math.floor(secs / 60) + 'm ago';
      if (secs < 86400) return Math.floor(secs / 3600) + 'h ago';
      return Math.floor(secs / 86400) + 'd ago';
    }
  };
}
