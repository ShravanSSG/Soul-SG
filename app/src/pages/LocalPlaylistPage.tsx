import { useEffect, useMemo, useState } from 'react';
import { useNavigate, useParams } from 'react-router';
import { ListMusic, Trash2 } from 'lucide-react';
import { ConfirmDialog } from '@/components/ConfirmDialog';
import { DetailHeader, detailButton } from '@/components/music/DetailHeader';
import { playList, shuffleList } from '@/components/music/play';
import { EmptyState } from '@/components/music/States';
import { TrackList } from '@/components/music/TrackList';
import { PageHeader } from '@/components/PageHeader';
import {
  deleteLocalPlaylist,
  ensureLocalPlaylistsLoaded,
  localTracksToMusicTracks,
  toLocalHeaderInfo,
  useLocalPlaylists,
} from '@/data/music/localPlaylists';
import { useArtworkColor } from '@/lib/artworkColor';
import { usePageTint } from '@/lib/usePageTint';
import { PlaylistSkeleton } from '@/skeletons/PageSkeletons';
import { toast } from '@/state/toast';
import { detailFooter } from './pageStyles';

/** A native, user-created local Soul-SG playlist (login-free, separate from imported playlists). */
export default function LocalPlaylistPage() {
  const id = decodeURIComponent(useParams().id ?? '');
  const navigate = useNavigate();
  const loaded = useLocalPlaylists((s) => s.loaded);
  const playlist = useLocalPlaylists((s) => s.playlists.find((p) => p.id === id) ?? null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [deleting, setDeleting] = useState(false);

  useEffect(() => {
    void ensureLocalPlaylistsLoaded();
  }, []);

  const header = useMemo(() => (playlist ? toLocalHeaderInfo(playlist) : null), [playlist]);
  const tracks = useMemo(() => (playlist ? localTracksToMusicTracks(playlist.tracks) : []), [playlist]);
  usePageTint(useArtworkColor(header?.thumbnail ?? null));

  if (!loaded) return <PlaylistSkeleton />;
  if (!playlist || !header) {
    return (
      <>
        <PageHeader title="Playlist" />
        <EmptyState
          title="Playlist not found"
          detail="This local playlist may have been deleted."
        />
      </>
    );
  }

  const context = { source: { title: playlist.name, type: 'playlist' as const, id: playlist.id } };

  async function handleConfirmDelete() {
    if (deleting || !playlist) return;
    setDeleting(true);
    try {
      await deleteLocalPlaylist(playlist.id);
      toast(`Deleted “${playlist.name}”`);
      setConfirmDelete(false);
      navigate('/home', { replace: true });
    } catch {
      toast('Couldn’t delete this playlist');
    } finally {
      setDeleting(false);
    }
  }

  return (
    <>
      <DetailHeader
        info={header}
        source={context.source}
        canPlay={tracks.length > 0}
        onPlay={() => playList(tracks, 0, context)}
        onShuffle={() => shuffleList(tracks, context)}
        rightActions={
          <button
            type="button"
            className={detailButton.circle}
            aria-label="Delete playlist"
            title="Delete playlist"
            disabled={deleting}
            onClick={() => setConfirmDelete(true)}
          >
            <Trash2 size={16} />
          </button>
        }
      />

      {tracks.length === 0 ? (
        <div className="mx-auto my-16 flex max-w-[420px] flex-col items-center gap-3 px-(--body-gutter) text-center">
          <div className="grid size-16 place-items-center rounded-[18px] bg-quinary text-secondary ring-1 ring-white/10">
            <ListMusic size={30} strokeWidth={1.6} />
          </div>
          <p className="type-title-2-emphasized text-primary">No songs yet</p>
          <p className="type-body-tall text-secondary">
            Add songs using the Add to playlist option.
          </p>
        </div>
      ) : (
        <TrackList tracks={tracks} variant="playlist" source={context.source} />
      )}

      <footer className={detailFooter}>
        <p>{header.meta} · Local playlist</p>
      </footer>

      {confirmDelete && (
        <ConfirmDialog
          title={`Delete “${playlist.name}”?`}
          confirmLabel={deleting ? 'Deleting…' : 'Delete'}
          onConfirm={() => void handleConfirmDelete()}
          onCancel={() => !deleting && setConfirmDelete(false)}
        >
          Only this playlist and its song references will be removed. Downloaded audio, lyrics, thumbnails, and cached files will not be deleted.
        </ConfirmDialog>
      )}
    </>
  );
}
