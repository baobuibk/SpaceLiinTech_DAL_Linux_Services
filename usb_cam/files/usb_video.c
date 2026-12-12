// SPDX-License-Identifier: MIT
// Record one bounded MJPEG stream. The usb_cam parent owns the mux and publication.
#include <gst/gst.h>
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <unistd.h>

#define QUEUE_BYTES (16u * 1024u * 1024u)

typedef struct {
    guint width, height;
    gboolean first;
    gint written, rejected;
} Frames;

static gboolean valid_jpeg(const guint8 *p, gsize n, const Frames *f)
{
    if (n < 4 || p[0] != 0xff || p[1] != 0xd8) return FALSE;
    gboolean size_ok = FALSE;
    for (gsize i = 2; i + 3 < n && p[i] == 0xff;) {
        while (i < n && p[i] == 0xff) i++;
        if (i + 3 > n) break;
        guint marker = p[i++];
        guint len = GST_READ_UINT16_BE(p + i);
        if (len < 2 || len > n - i) break;
        if (marker >= 0xc0 && marker <= 0xc2 && len >= 8)
            size_ok = GST_READ_UINT16_BE(p + i + 3) == f->height &&
                      GST_READ_UINT16_BE(p + i + 5) == f->width;
        i += len;
        if (marker == 0xda) {
            while (n > i && p[n-1] == 0) n--;
            return size_ok && n >= i + 2 && p[n-2] == 0xff && p[n-1] == 0xd9;
        }
    }
    return FALSE;
}

static GstPadProbeReturn check_frame(GstPad *pad, GstPadProbeInfo *info, gpointer data)
{
    (void)pad;
    Frames *f = data;
    GstBuffer *buf = GST_PAD_PROBE_INFO_BUFFER(info);
    if (f->first) {
        f->first = FALSE;
        return GST_PAD_PROBE_DROP;
    }
    GstMapInfo map;
    gboolean ok = FALSE;
    if (!GST_BUFFER_FLAG_IS_SET(buf, GST_BUFFER_FLAG_CORRUPTED) &&
        gst_buffer_map(buf, &map, GST_MAP_READ)) {
        ok = valid_jpeg(map.data, map.size, f);
        gst_buffer_unmap(buf, &map);
    }
    if (!ok) {
        g_atomic_int_inc(&f->rejected);
        return GST_PAD_PROBE_DROP;
    }
    // Return the V4L2 buffer to its small capture pool as soon as we enqueue.
    GstBuffer *copy = gst_buffer_copy_deep(buf);
    if (!copy) {
        g_atomic_int_inc(&f->rejected);
        return GST_PAD_PROBE_DROP;
    }
    GST_PAD_PROBE_INFO_DATA(info) = copy;
    gst_buffer_unref(buf);
    g_atomic_int_inc(&f->written);
    return GST_PAD_PROBE_OK;
}

static gboolean space_available(const char *path)
{
    struct statvfs fs;
    struct stat avi;
    return stat(path, &avi) == 0 && statvfs(path, &fs) == 0 && fs.f_frsize &&
           (guint64)fs.f_bavail * fs.f_frsize > (guint64)avi.st_size + 101 * 1024 * 1024;
}

static void notify_state(int control, char state)
{
    if (control >= 0) (void)send(control, &state, 1, MSG_NOSIGNAL);
}

static gboolean record_stream(GstElement *source, const char *path, guint width, guint height,
                              guint fps, guint seconds, int control)
{
    GstElement *pipe = gst_pipeline_new(NULL);
    GstElement *filter = gst_element_factory_make("capsfilter", NULL);
    GstElement *queue = gst_element_factory_make("queue", NULL);
    GstElement *mux = gst_element_factory_make("avimux", NULL);
    GstElement *sink = gst_element_factory_make("filesink", NULL);
    if (!pipe || !source || !filter || !queue || !mux || !sink) {
        g_printerr("USB video requires v4l2src, capsfilter, queue, avimux and filesink\n");
        return FALSE;
    }
    GstCaps *caps = gst_caps_new_simple("image/jpeg", "width", G_TYPE_INT, (gint)width,
        "height", G_TYPE_INT, (gint)height, "framerate", GST_TYPE_FRACTION, fps, 1, NULL);
    g_object_set(filter, "caps", caps, NULL);
    gst_caps_unref(caps);
    g_object_set(sink, "location", path, "sync", FALSE, NULL);
    g_object_set(queue, "max-size-bytes", QUEUE_BYTES, "max-size-time", (guint64)0,
                 "max-size-buffers", 0u, NULL);
    gst_bin_add_many(GST_BIN(pipe), source, filter, queue, mux, sink, NULL);
    Frames frames = {.width=width, .height=height, .first=TRUE};
    GstPad *pad = gst_element_get_static_pad(filter, "src");
    gst_pad_add_probe(pad, GST_PAD_PROBE_TYPE_BUFFER, check_frame, &frames, NULL);
    gst_object_unref(pad);

    gboolean ok = FALSE, finishing = FALSE, stop = FALSE;
    gint64 now = g_get_monotonic_time(), started = 0, last_frame = now;
    gint64 deadline = now + 10 * G_TIME_SPAN_SECOND;
    gint previous = 0;
    guint peak_queue = 0;
    gint64 backpressure_since = 0;
    GstBus *bus = gst_element_get_bus(pipe);
    if (!gst_element_link_many(source, filter, queue, mux, sink, NULL) ||
        gst_element_set_state(pipe, GST_STATE_PLAYING) == GST_STATE_CHANGE_FAILURE) {
        g_printerr("USB video could not start the requested MJPG mode\n");
        goto cleanup;
    }
    for (;;) {
        GstMessage *msg = gst_bus_timed_pop_filtered(bus, 50 * GST_MSECOND,
                                                     GST_MESSAGE_ERROR | GST_MESSAGE_EOS);
        now = g_get_monotonic_time();
        if (msg) {
            if (GST_MESSAGE_TYPE(msg) == GST_MESSAGE_ERROR) {
                GError *err = NULL;
                gst_message_parse_error(msg, &err, NULL);
                g_printerr("USB video: %s\n", err->message);
                g_error_free(err);
            } else {
                ok = finishing && g_atomic_int_get(&frames.written) > 0;
            }
            gst_message_unref(msg);
            break;
        }
        if (!space_available(path)) {
            g_printerr("USB video: storage reserve reached or volume unavailable\n");
            break;
        }
        guint queued = 0;
        g_object_get(queue, "current-level-bytes", &queued, NULL);
        peak_queue = MAX(peak_queue, queued);
        gint count = g_atomic_int_get(&frames.written);
        if (count != previous) {
            previous = count;
            last_frame = now;
            backpressure_since = 0;
            if (!started) {
                started = now;
                deadline = now + seconds * G_TIME_SPAN_SECOND;
                notify_state(control, 'R');
            }
        }
        if (finishing) {
            if (now >= deadline) {
                g_printerr("USB video: AVI finalization timed out (queued=%u bytes)\n", queued);
                break;
            }
            continue;
        }
        char command;
        ssize_t n = control < 0 ? -1 : recv(control, &command, 1, MSG_DONTWAIT);
        if (control >= 0 && n == 0) break;
        if (n == 1 && command == 'S') stop = TRUE;
        if (!started && now >= deadline) {
            g_printerr("USB video: no valid frame during startup\n");
            break;
        }
        if (started && queued >= QUEUE_BYTES) {
            if (!backpressure_since) backpressure_since = now;
            last_frame = now; // Input can block until the writer frees queue space.
            if (now - backpressure_since >= 8 * G_TIME_SPAN_SECOND) {
                g_printerr("USB video: AVI writer stalled with %u bytes queued\n", queued);
                break;
            }
        } else {
            backpressure_since = 0;
        }
        if (started && now - last_frame > 2 * G_TIME_SPAN_SECOND) {
            g_printerr("USB video: no valid camera frame for two seconds (queued=%u bytes)\n", queued);
            break;
        }
        if (started && (stop || now >= deadline)) {
            finishing = TRUE;
            deadline = now + 12 * G_TIME_SPAN_SECOND;
            notify_state(control, 'F');
            if (!gst_element_send_event(pipe, gst_event_new_eos())) break;
        }
    }
cleanup:
    gst_element_set_state(pipe, GST_STATE_NULL);
    gst_object_unref(bus);
    gst_object_unref(pipe);
    g_printerr("USB video: frames=%d rejected=%d finalized=%d peak_queue_bytes=%u\n",
               frames.written, frames.rejected, ok, peak_queue);
    return ok;
}

int main(int argc, char **argv)
{
    if (argc != 8) return 2;
    int width = atoi(argv[3]), height = atoi(argv[4]), fps = atoi(argv[5]), sec = atoi(argv[6]);
    if (width < 1 || height < 1 || fps < 1 || sec < 1 || sec > 60) return 2;
    gst_init(NULL, NULL);
    GstElement *source = gst_element_factory_make("v4l2src", NULL);
    if (source) g_object_set(source, "device", argv[1], NULL);
    return record_stream(source, argv[2], width, height, fps, sec, atoi(argv[7])) ? 0 : 1;
}
