import { useEffect, useRef, useState } from 'react';
import { useNavigate } from 'react-router';
import { Dialog, DialogButton, dialogField } from '@/components/Dialog';
import {
  addTrackToLocalPlaylist,
  closeCreatePlaylistDialog,
  createLocalPlaylist,
  formatLocalPlaylistError,
  useLocalPlaylists,
  validateLocalPlaylistName,
} from '@/data/music/localPlaylists';
import { toast } from '@/state/toast';

/** Shared Create Playlist dialog used by both the sidebar `+` button and TrackMenu `+ Create playlist`. */
export function CreatePlaylistDialogHost() {
  const createDialog = useLocalPlaylists((s) => s.createDialog);
  const playlists = useLocalPlaylists((s) => s.playlists);
  const navigate = useNavigate();
  const [name, setName] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (createDialog.open) {
      setName('');
      setError(null);
      setBusy(false);
      requestAnimationFrame(() => inputRef.current?.focus());
    }
  }, [createDialog.open]);

  if (!createDialog.open) return null;

  const handleClose = () => {
    if (busy) return;
    closeCreatePlaylistDialog();
  };

  const handleSubmit = async () => {
    if (busy) return;
    const validated = validateLocalPlaylistName(name, playlists);
    if (!validated.ok) {
      setError(validated.error.message);
      return;
    }
    setBusy(true);
    setError(null);
    const pendingTrack = createDialog.pendingTrack;
    const pendingTracks = createDialog.pendingTracks;
    const shouldNavigate = createDialog.navigateOnCreate;
    try {
      const created = await createLocalPlaylist(validated.value);
      if (pendingTracks && pendingTracks.length > 0) {
        let addedCount = 0;
        for (const t of pendingTracks) {
          const res = await addTrackToLocalPlaylist(created.id, t);
          if (res.added) addedCount++;
        }
        toast(
          addedCount > 0
            ? `Created “${created.name}” and added ${addedCount} ${addedCount === 1 ? 'song' : 'songs'}`
            : `Created “${created.name}”`,
        );
      } else if (pendingTrack) {
        const added = await addTrackToLocalPlaylist(created.id, pendingTrack);
        if (added.added) {
          toast(`Created “${created.name}” and added “${pendingTrack.title}”`);
        } else {
          toast(`Created “${created.name}”`);
        }
      } else {
        toast(`Created “${created.name}”`);
      }
      closeCreatePlaylistDialog();
      if (shouldNavigate) {
        navigate(`/local-playlist/${encodeURIComponent(created.id)}`);
      }
    } catch (err) {
      setError(formatLocalPlaylistError(err).message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      title="New playlist"
      description={
        createDialog.pendingTracks && createDialog.pendingTracks.length > 0
          ? `Creates a local playlist and adds ${createDialog.pendingTracks.length} selected ${createDialog.pendingTracks.length === 1 ? 'song' : 'songs'}.`
          : createDialog.pendingTrack
            ? `Creates a local playlist and adds “${createDialog.pendingTrack.title}”.`
            : 'Creates a local playlist stored on this device.'
      }
      onClose={handleClose}
      onSubmit={() => void handleSubmit()}
      actions={
        <>
          <DialogButton tone="secondary" onClick={handleClose} disabled={busy}>
            Cancel
          </DialogButton>
          <DialogButton tone="primary" type="submit" disabled={busy || !name.trim()}>
            {busy ? 'Creating…' : 'Create'}
          </DialogButton>
        </>
      }
    >
      <input
        ref={inputRef}
        type="text"
        className={dialogField}
        placeholder="Playlist name"
        aria-label="Playlist name"
        value={name}
        maxLength={120}
        onChange={(e) => {
          setName(e.target.value);
          if (error) setError(null);
        }}
      />
      {error && (
        <p className="type-callout text-red" role="alert">
          {error}
        </p>
      )}
    </Dialog>
  );
}
