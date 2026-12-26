import { ChevronRight, FolderOpen, Play, Plus, RotateCcw, Trash2 } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { useNavigate } from 'react-router';
import { AddToPlaylistIcon, AlbumIcon, ArtistIcon, PlayLastIcon, PlayNextIcon } from '@/components/icons/MenuIcons';
import { Menu, MenuHeader, MenuItem, MenuSeparator, MenuView } from '@/components/Menu';
import { LocalPlaylistChoices } from '@/components/music/TrackMenu';
import {
  addTrackToLocalPlaylist,
  ensureLocalPlaylistsLoaded,
  formatLocalPlaylistError,
  formatLocalTrackCount,
  openCreatePlaylistDialog,
  useLocalPlaylists,
} from '@/data/music/localPlaylists';
import type { Track } from '@/data/music/types';
import { desktop, type HistoryEntryDto } from '@/desktop';
import { useDownloads } from '@/playback/download';
import { historyEntryToTrack, getHistoryPrimaryAction, playHistoryEntry, removeHistoryItems } from '@/playback/localHistory';
import { albumPageFor, artistPageFor } from '@/shell/nowPlayingLinks';
import { usePlayer } from '@/state/player';
import { toast } from '@/state/toast';
import { useUi } from '@/state/ui';

/**
 * Multi-track playlist picker reusing Soul-SG's exact `useLocalPlaylists` store
 * and `CreatePlaylistDialog`. Never introduces a second playlist system.
 */
export function BulkLocalPlaylistChoices({
  tracks,
  onDone,
}: {
  tracks: readonly Track[];
  onDone: () => void;
}) {
  const playlists = useLocalPlaylists((s) => s.playlists);
  const loaded = useLocalPlaylists((s) => s.loaded);

  useEffect(() => {
    void ensureLocalPlaylistsLoaded();
  }, []);

  return (
    <>
      <MenuHeader>Add {tracks.length} {tracks.length === 1 ? 'song' : 'songs'} to playlist</MenuHeader>
      {!loaded && (
        <MenuItem disabled onSelect={() => {}}>
          Loading…
        </MenuItem>
      )}
      {loaded && playlists.length === 0 && (
        <MenuItem disabled onSelect={() => {}}>
          No playlists created yet
        </MenuItem>
      )}
      {playlists.map((playlist) => (
        <MenuItem
          key={playlist.id}
          description={formatLocalTrackCount(playlist.tracks.length)}
          onSelect={() => {
            onDone();
            void (async () => {
              let added = 0;
              let duplicates = 0;
              try {
                for (const track of tracks) {
                  const res = await addTrackToLocalPlaylist(playlist.id, track);
                  if (res.added) added++;
                  else if (res.duplicate) duplicates++;
                }
                if (added > 0 && duplicates > 0) {
                  toast(`Added ${added} to “${playlist.name}” (${duplicates} already there)`);
                } else if (added > 0) {
                  toast(`Added ${added} ${added === 1 ? 'song' : 'songs'} to “${playlist.name}”`);
                } else {
                  toast('Already in this playlist');
                }
              } catch (err) {
                toast(formatLocalPlaylistError(err).message);
              }
            })();
          }}
        >
          {playlist.name}
        </MenuItem>
      ))}
      <MenuSeparator />
      <MenuItem
        icon={<Plus size={16} />}
        onSelect={() => {
          onDone();
          openCreatePlaylistDialog({ tracks, navigateOnCreate: true });
        }}
      >
        Create playlist
      </MenuItem>
    </>
  );
}

/**
 * Right-click / overflow context menu for History entries, built directly on
 * Soul-SG's native `<Menu>` component and reusing `<LocalPlaylistChoices />`.
 */
export function HistoryContextMenu({
  entry,
  x,
  y,
  anchorEl,
  onClose,
}: {
  entry: HistoryEntryDto;
  x: number;
  y: number;
  anchorEl?: HTMLElement | null;
  onClose: () => void;
}) {
  const virtualRef = useRef<HTMLDivElement | null>(null);
  const [resolvedAnchor, setResolvedAnchor] = useState<HTMLElement | null>(anchorEl ?? null);
  const [view, setView] = useState<'main' | 'playlists'>('main');
  const navigate = useNavigate();
  const downloadedPath = useDownloads((s) => s.downloaded[entry.videoId]);

  useEffect(() => {
    if (anchorEl) {
      setResolvedAnchor(anchorEl);
    } else if (virtualRef.current) {
      setResolvedAnchor(virtualRef.current);
    }
  }, [anchorEl]);

  const track = historyEntryToTrack(entry);
  const primaryAction = getHistoryPrimaryAction(entry);
  const isLocalFile = entry.videoId.startsWith('disk:') || Boolean(downloadedPath);
  const revealTarget = downloadedPath || (entry.videoId.startsWith('disk:') ? entry.videoId.slice(5) : null);
  const canReveal = Boolean(isLocalFile && revealTarget && !entry.unavailable && desktop?.downloads?.reveal);
  const canGoArtist = !entry.videoId.startsWith('src:') && !entry.videoId.startsWith('disk:') && track.artists.length > 0;
  const canGoAlbum =
    !entry.videoId.startsWith('src:') &&
    !entry.videoId.startsWith('disk:') &&
    Boolean(entry.albumId || entry.albumName);

  const placement = y > window.innerHeight * 0.62 ? 'above-start' : 'below-start';

  const go = (resolve: () => Promise<string>) => {
    onClose();
    resolve()
      .then((href) => {
        useUi.getState().setFullScreen(false);
        navigate(href);
      })
      .catch(() => toast('Couldn’t open that page'));
  };

  return (
    <>
      {!anchorEl &&
        createPortal(
          <div
            ref={virtualRef}
            aria-hidden="true"
            className="pointer-events-none fixed z-0 size-px"
            style={{ left: Math.max(8, Math.min(x, window.innerWidth - 260)), top: Math.max(8, y) }}
          />,
          document.body,
        )}
      {resolvedAnchor && (
        <Menu
          anchor={resolvedAnchor}
          placement={anchorEl ? 'below-end' : placement}
          onClose={onClose}
          label={entry.title}
          panelClassName="w-[244px]"
        >
          <MenuView viewKey={view} depth={view === 'main' ? 0 : 1}>
            {view === 'playlists' ? (
              <LocalPlaylistChoices track={track} onDone={onClose} onBack={() => setView('main')} />
            ) : (
              <>
              <MenuItem
                icon={<Play size={16} />}
                disabled={entry.unavailable}
                description={primaryAction.positionLabel ? `from ${primaryAction.positionLabel}` : null}
                onSelect={() => {
                  onClose();
                  playHistoryEntry(entry, primaryAction.resume);
                }}
              >
                {primaryAction.label}
              </MenuItem>
              {primaryAction.resume && (
                <MenuItem
                  icon={<RotateCcw size={16} />}
                  disabled={entry.unavailable}
                  onSelect={() => {
                    onClose();
                    playHistoryEntry(entry, false);
                  }}
                >
                  Play from start
                </MenuItem>
              )}
              <MenuSeparator />
              <MenuItem
                icon={<PlayNextIcon size={17} />}
                disabled={entry.unavailable}
                onSelect={() => {
                  onClose();
                  usePlayer.getState().playNext([track]);
                  toast('Playing next');
                }}
              >
                Play next
              </MenuItem>
              <MenuItem
                icon={<PlayLastIcon size={17} />}
                disabled={entry.unavailable}
                onSelect={() => {
                  onClose();
                  usePlayer.getState().addToQueue([track]);
                  toast('Added to queue');
                }}
              >
                Add to queue
              </MenuItem>
              <MenuItem
                icon={<AddToPlaylistIcon size={17} />}
                trailing={<ChevronRight size={14} />}
                onSelect={() => setView('playlists')}
              >
                Add to playlist
              </MenuItem>
              {(canGoArtist || canGoAlbum || canReveal) && <MenuSeparator />}
              {canGoArtist && (
                <MenuItem
                  icon={<ArtistIcon size={17} />}
                  description={entry.artist || null}
                  onSelect={() => go(() => artistPageFor(track.videoId, track.artists[0]!))}
                >
                  Go to artist
                </MenuItem>
              )}
              {canGoAlbum && (
                <MenuItem
                  icon={<AlbumIcon size={17} />}
                  description={entry.albumName ?? null}
                  onSelect={() =>
                    go(() =>
                      albumPageFor(track.videoId, track.album, [entry.title, entry.artist].filter(Boolean).join(' ')),
                    )
                  }
                >
                  Go to album
                </MenuItem>
              )}
              {canReveal && revealTarget && (
                <MenuItem
                  icon={<FolderOpen size={17} />}
                  onSelect={() => {
                    onClose();
                    void desktop?.downloads?.reveal?.(revealTarget);
                  }}
                >
                  Show in File Explorer
                </MenuItem>
              )}
              <MenuSeparator />
              <MenuItem
                icon={<Trash2 size={16} />}
                destructive
                onSelect={() => {
                  onClose();
                  void removeHistoryItems([entry.id]);
                }}
              >
                Remove from history
              </MenuItem>
              </>
            )}
          </MenuView>
        </Menu>
      )}
    </>
  );
}
