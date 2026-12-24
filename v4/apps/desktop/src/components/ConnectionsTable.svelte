<script lang="ts">
  import { t } from "../lib/i18n";
  import { formatConnectionState, formatProtocolLabel } from "../lib/localizedUi";
  import {
    getNetworkState,
    getFilteredConnections,
    type NetworkConnection,
  } from "../stores/network.svelte";

  const networkState = getNetworkState();

  function updateProtocolFilter(event: Event) {
    networkState.filter.protocol = (event.currentTarget as HTMLSelectElement).value;
  }

  function updateProcessFilter(event: Event) {
    networkState.filter.process = (event.currentTarget as HTMLInputElement).value;
  }

  function updateHostFilter(event: Event) {
    networkState.filter.host = (event.currentTarget as HTMLInputElement).value;
  }

  function updateHideLocalhost(event: Event) {
    networkState.filter.hideLocalhost = (event.currentTarget as HTMLInputElement).checked;
  }

  function updateOnlyEstablished(event: Event) {
    networkState.filter.onlyEstablished = (event.currentTarget as HTMLInputElement).checked;
  }

  function updateMinSpeed(event: Event) {
    networkState.filter.minSpeed = Number((event.currentTarget as HTMLInputElement).value) || 0;
  }

  let sortColumn = $state("bytes_up");
  let sortDirection = $state(-1);
  let expandedRow = $state<string | null>(null);

  // Unique per-connection identity (pid + socket 4-tuple): a process can own
  // many sockets, so keying expansion by pid alone expands every row of it.
  function connectionKey(conn: NetworkConnection): string {
    return [
      conn.process_id,
      conn.protocol,
      conn.local_address,
      conn.local_port,
      conn.remote_address,
      conn.remote_port,
    ].join("|");
  }

  function toggleSort(col: string) {
    if (sortColumn === col) {
      sortDirection *= -1;
    } else {
      sortColumn = col;
      sortDirection = -1;
    }
  }

  function ariaSortFor(col: string): "ascending" | "descending" | "none" {
    if (sortColumn !== col) return "none";
    return sortDirection === 1 ? "ascending" : "descending";
  }

  function toggleRowExpand(conn: (typeof sortedConnections)[number]) {
    const key = connectionKey(conn);
    expandedRow = expandedRow === key ? null : key;
  }

  const sortedConnections = $derived.by(() => {
    const connections = getFilteredConnections();
    return [...connections].sort((a, b) => {
      const valA = a[sortColumn as keyof typeof a];
      const valB = b[sortColumn as keyof typeof b];

      if (typeof valA === "string" && typeof valB === "string") {
        return compareStringsNumeric(valA, valB) * sortDirection;
      }
      if (typeof valA === "number" && typeof valB === "number") {
        return (valA - valB) * sortDirection;
      }
      return 0;
    });
  });

  import { formatNetworkRate as formatSpeed, formatBytes, compareStringsNumeric } from "../lib/formatting";

  function getSpeedColor(bytesPerSec: number) {
    if (bytesPerSec > 1024 * 1024) return "text-red-500";
    if (bytesPerSec > 100 * 1024) return "text-yellow-500";
    return "text-green-500";
  }
</script>

<div class="connections-table-container">
  <div class="network-filters">
    <select value={networkState.filter.protocol} onchange={updateProtocolFilter} aria-label={t("networkConnections.protocolFilter")}>
      <option value="">{t("networkConnections.allProtocols")}</option>
      <option value="TCP">{formatProtocolLabel("TCP")}</option>
      <option value="UDP">{formatProtocolLabel("UDP")}</option>
    </select>

    <input type="text" placeholder={t("networkConnections.filterByProcess")} value={networkState.filter.process} oninput={updateProcessFilter} />
    <input type="text" placeholder={t("networkConnections.filterByHost")} value={networkState.filter.host} oninput={updateHostFilter} />

    <label>
      <input type="checkbox" checked={networkState.filter.hideLocalhost} onchange={updateHideLocalhost} />
      {t("networkConnections.hideLocalhost")}
    </label>

    <label>
      <input type="checkbox" checked={networkState.filter.onlyEstablished} onchange={updateOnlyEstablished} />
      {t("networkConnections.onlyEstablished")}
    </label>

    <input type="number" placeholder={t("networkConnections.minSpeed")} value={networkState.filter.minSpeed} oninput={updateMinSpeed} />
  </div>

  <div class="table-scroll">
  <table class="connections-table">
    <thead>
      <tr>
        <th scope="col" aria-sort={ariaSortFor("process_name")}><button type="button" class="sort-button" onclick={() => toggleSort("process_name")}>{t("networkConnections.columns.process")}</button></th>
        <th scope="col" aria-sort={ariaSortFor("protocol")}><button type="button" class="sort-button" onclick={() => toggleSort("protocol")}>{t("networkConnections.columns.protocol")}</button></th>
        <th scope="col" aria-sort={ariaSortFor("local_address")}><button type="button" class="sort-button" onclick={() => toggleSort("local_address")}>{t("networkConnections.columns.local")}</button></th>
        <th scope="col" aria-sort={ariaSortFor("remote_address")}><button type="button" class="sort-button" onclick={() => toggleSort("remote_address")}>{t("networkConnections.columns.remote")}</button></th>
        <th scope="col" aria-sort={ariaSortFor("remote_hostname")}><button type="button" class="sort-button" onclick={() => toggleSort("remote_hostname")}>{t("networkConnections.columns.hostname")}</button></th>
        <th scope="col" aria-sort={ariaSortFor("bytes_per_sec_up")}><button type="button" class="sort-button" onclick={() => toggleSort("bytes_per_sec_up")}>{t("networkConnections.columns.uploadSpeed")}</button></th>
        <th scope="col" aria-sort={ariaSortFor("bytes_per_sec_down")}><button type="button" class="sort-button" onclick={() => toggleSort("bytes_per_sec_down")}>{t("networkConnections.columns.downloadSpeed")}</button></th>
        <th scope="col" aria-sort={ariaSortFor("state")}><button type="button" class="sort-button" onclick={() => toggleSort("state")}>{t("networkConnections.columns.state")}</button></th>
      </tr>
    </thead>
    <tbody>
      {#each sortedConnections as conn, i (`${connectionKey(conn)}-${i}`)}
        <tr
          tabindex="0"
          aria-expanded={expandedRow === connectionKey(conn)}
          onclick={() => toggleRowExpand(conn)}
          onkeydown={(event: KeyboardEvent) => {
            if (event.key === "Enter" || event.key === " ") {
              event.preventDefault();
              toggleRowExpand(conn);
            }
          }}
        >
          <td>{conn.process_name || t("networkConnections.unknownProcess")} ({conn.process_id})</td>
          <td>{formatProtocolLabel(conn.protocol)}</td>
          <td>{conn.local_address}:{conn.local_port}</td>
          <td>{conn.remote_address}:{conn.remote_port}</td>
          <td>{conn.remote_hostname || conn.remote_address}</td>
          <td class={getSpeedColor(conn.bytes_per_sec_up)}>{formatSpeed(conn.bytes_per_sec_up)}</td>
          <td class={getSpeedColor(conn.bytes_per_sec_down)}>{formatSpeed(conn.bytes_per_sec_down)}</td>
          <td>{formatConnectionState(conn.state)}</td>
        </tr>
        {#if expandedRow === connectionKey(conn)}
          <tr class="expanded-row">
            <td colspan="8">
              <div class="expanded-details">
                <p><strong>{t("networkConnections.totalUp")}</strong> {formatBytes(conn.bytes_up)}</p>
                <p><strong>{t("networkConnections.totalDown")}</strong> {formatBytes(conn.bytes_down)}</p>
              </div>
            </td>
          </tr>
        {/if}
      {/each}
    </tbody>
  </table>
  </div>
</div>

<style>
  .connections-table-container {
    display: flex;
    flex-direction: column;
    gap: 1rem;
    height: 100%;
  }

  .network-filters {
    display: flex;
    gap: 1rem;
    align-items: center;
    flex-wrap: wrap;
    padding: 0.5rem;
    background: var(--bg-surface, #f5f5f5);
    border-radius: 4px;
  }

  .table-scroll {
    overflow-x: auto;
    overflow-y: auto;
    flex: 1;
    min-height: 0;
  }

  .connections-table {
    width: 100%;
    min-width: 640px;
    border-collapse: collapse;
    text-align: left;
  }

  .connections-table th {
    cursor: pointer;
    padding: 0.5rem;
    background: var(--bg-alt);
  }

  .connections-table th .sort-button {
    background: none;
    border: none;
    font: inherit;
    color: inherit;
    cursor: pointer;
    width: 100%;
    padding: 0;
    text-align: inherit;
  }

  .connections-table td {
    padding: 0.5rem;
    border-bottom: 1px solid var(--border);
  }

  .connections-table tr:hover td {
    background: var(--bg-hover, #f0f0f0);
    cursor: pointer;
  }

  .text-red-500 { color: var(--danger); }
  .text-yellow-500 { color: var(--warning); }
  .text-green-500 { color: var(--success); }

  .expanded-row td {
    background: var(--bg-secondary);
    padding: 1rem;
    border-bottom: 2px solid var(--border);
  }
</style>
