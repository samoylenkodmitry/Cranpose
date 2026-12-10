// presentwatch: prints when the X server changes the picture of each window
// created after it starts, and the first change that shows more than one
// color, so linux.py reads an app's first frame from the server itself.
// MangoHud's log starts too late for that (0.2 to 1.1 s after a launch), and
// the Damage extension reports a window's changes whatever draws them: a
// Vulkan or GL present, or a picture a program put on the CPU.
//
// Lines on standard output, times in microseconds of CLOCK_MONOTONIC (the
// clock of Python's time.monotonic on Linux), from the X server's own
// millisecond time of each change:
//   ready NOW                 selected on the root window
//   window WINDOW PARENT PID  a window and the process of its client
//   change WINDOW TIME        the window's picture changed
//   content WINDOW TIME       the first change of the window that shows more
//                             than one color
//
// A window shows one color, its background or a cleared image, until the
// app's first frame reaches it: Cranpose presents a cleared image as soon as
// its window has a surface. So after each change of a window that showed no
// more than that yet, the window's picture is read: a channel that differs by
// more than 8 from the first pixel's, two pixels in from the edges, is the
// first frame. The picture holds the last change the server made before it
// read it, so when a later change of the window came in before the picture
// did, the first frame is that later one.
//
// Build: cc -O2 -o presentwatch presentwatch.c $(pkg-config --cflags --libs xcb xcb-damage xcb-res)

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <xcb/damage.h>
#include <xcb/res.h>
#include <xcb/xcb.h>

enum { MARGIN = 2, TOLERANCE = 8, HELD_EVENTS = 64 };

static uint64_t now_us(void) {
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return (uint64_t)now.tv_sec * 1000000u + (uint64_t)now.tv_nsec / 1000u;
}

// The X server's millisecond time, which Xorg reads from CLOCK_MONOTONIC and
// wraps at 32 bits, in microseconds of that clock.
static uint64_t server_us(xcb_timestamp_t time) {
    uint64_t now_ms = now_us() / 1000u;
    uint32_t behind = (uint32_t)now_ms - time;
    return (now_ms - behind) * 1000u;
}

// The windows selected on, each with its damage object and whether it showed
// more than one color: a window found twice (its creation event and its
// parent's tree) is selected once, so each change prints once.
struct watched {
    xcb_window_t window;
    xcb_damage_damage_t damage;
    int shown;
};
static struct watched *watched;
static size_t watched_len, watched_cap;

static struct watched *find_window(xcb_window_t window) {
    for (size_t i = 0; i < watched_len; i++) {
        if (watched[i].window == window) {
            return &watched[i];
        }
    }
    return NULL;
}

static struct watched *add(xcb_window_t window, xcb_damage_damage_t damage) {
    if (watched_len == watched_cap) {
        watched_cap = watched_cap ? watched_cap * 2 : 256;
        watched = realloc(watched, watched_cap * sizeof *watched);
        if (!watched) {
            perror("presentwatch");
            exit(1);
        }
    }
    watched[watched_len] = (struct watched){.window = window, .damage = damage, .shown = 0};
    return &watched[watched_len++];
}

static uint32_t client_pid(xcb_connection_t *connection, xcb_window_t window) {
    xcb_res_client_id_spec_t spec = {.client = window, .mask = XCB_RES_CLIENT_ID_MASK_LOCAL_CLIENT_PID};
    xcb_res_query_client_ids_reply_t *reply =
        xcb_res_query_client_ids_reply(connection, xcb_res_query_client_ids(connection, 1, &spec), NULL);
    uint32_t pid = 0;
    if (!reply) {
        return pid;
    }
    for (xcb_res_client_id_value_iterator_t ids = xcb_res_query_client_ids_ids_iterator(reply); ids.rem;
         xcb_res_client_id_value_next(&ids)) {
        if ((ids.data->spec.mask & XCB_RES_CLIENT_ID_MASK_LOCAL_CLIENT_PID) &&
            xcb_res_client_id_value_value_length(ids.data) > 0) {
            pid = xcb_res_client_id_value_value(ids.data)[0];
        }
    }
    free(reply);
    return pid;
}

// Selects a window's changes and the creation of its children, then takes
// the children made before that selection from its tree.
static void watch(xcb_connection_t *connection, xcb_window_t window, xcb_window_t parent) {
    if (find_window(window)) {
        return;
    }
    xcb_damage_damage_t damage = xcb_generate_id(connection);
    add(window, damage);
    uint32_t mask = XCB_EVENT_MASK_SUBSTRUCTURE_NOTIFY;
    xcb_change_window_attributes(connection, window, XCB_CW_EVENT_MASK, &mask);
    xcb_damage_create(connection, damage, window, XCB_DAMAGE_REPORT_LEVEL_NON_EMPTY);
    printf("window %u %u %u\n", window, parent, client_pid(connection, window));
    xcb_query_tree_reply_t *tree = xcb_query_tree_reply(connection, xcb_query_tree(connection, window), NULL);
    if (!tree) {
        return;
    }
    xcb_window_t *children = xcb_query_tree_children(tree);
    int count = xcb_query_tree_children_length(tree);
    for (int i = 0; i < count; i++) {
        watch(connection, children[i], window);
    }
    free(tree);
}

// Whether the window's picture shows more than one color, by the rule above.
// A window of another depth than 24 or 32 bits counts as showing content.
static int shows_content(xcb_connection_t *connection, xcb_window_t window) {
    xcb_get_geometry_reply_t *geometry =
        xcb_get_geometry_reply(connection, xcb_get_geometry(connection, window), NULL);
    if (!geometry) {
        return 0;
    }
    uint16_t width = geometry->width, height = geometry->height;
    uint8_t depth = geometry->depth;
    free(geometry);
    if (depth != 24 && depth != 32) {
        return 1;
    }
    if (width <= 2 * MARGIN || height <= 2 * MARGIN) {
        return 0;
    }
    xcb_get_image_reply_t *image = xcb_get_image_reply(
        connection, xcb_get_image(connection, XCB_IMAGE_FORMAT_Z_PIXMAP, window, 0, 0, width, height, ~0u), NULL);
    if (!image) {
        return 0;
    }
    const uint8_t *pixels = xcb_get_image_data(image);
    size_t stride = (size_t)xcb_get_image_data_length(image) / height;
    const uint8_t *background = pixels + MARGIN * stride + MARGIN * 4;
    int content = 0;
    for (int row = MARGIN; row < height - MARGIN && !content; row++) {
        const uint8_t *line = pixels + (size_t)row * stride;
        for (int column = MARGIN; column < width - MARGIN && !content; column++) {
            for (int channel = 0; channel < 3; channel++) {
                int difference = line[column * 4 + channel] - background[channel];
                if (difference > TOLERANCE || difference < -TOLERANCE) {
                    content = 1;
                    break;
                }
            }
        }
    }
    free(image);
    return content;
}

static uint8_t damage_notify;

static xcb_damage_notify_event_t *as_change(xcb_generic_event_t *event) {
    return (event->response_type & 0x7f) == damage_notify ? (xcb_damage_notify_event_t *)event : NULL;
}

// Events read while waiting for a picture, handled after it in their order.
static xcb_generic_event_t *held[HELD_EVENTS];
static size_t held_len, held_next;

static xcb_generic_event_t *next_event(xcb_connection_t *connection) {
    if (held_next < held_len) {
        return held[held_next++];
    }
    held_len = held_next = 0;
    // The requests of the last event, such as its damage subtract, reach the
    // server before the wait: XCB sends nothing while it waits for an event.
    xcb_flush(connection);
    return xcb_wait_for_event(connection);
}

static void probe(xcb_connection_t *connection, struct watched *window, xcb_timestamp_t time) {
    if (!shows_content(connection, window->window)) {
        return;
    }
    window->shown = 1;
    // A later change of the window that came in before the picture may be the
    // one it holds.
    xcb_generic_event_t *event;
    while (held_len < HELD_EVENTS && (event = xcb_poll_for_queued_event(connection))) {
        held[held_len++] = event;
    }
    for (size_t i = held_next; i < held_len; i++) {
        xcb_damage_notify_event_t *later = as_change(held[i]);
        if (later && later->drawable == window->window) {
            time = later->timestamp;
        }
    }
    printf("content %u %llu\n", window->window, (unsigned long long)server_us(time));
}

int main(void) {
    setvbuf(stdout, NULL, _IOLBF, 0);
    xcb_connection_t *connection = xcb_connect(NULL, NULL);
    if (xcb_connection_has_error(connection)) {
        fprintf(stderr, "presentwatch: no X display\n");
        return 1;
    }
    const xcb_query_extension_reply_t *damage = xcb_get_extension_data(connection, &xcb_damage_id);
    const xcb_query_extension_reply_t *res = xcb_get_extension_data(connection, &xcb_res_id);
    if (!damage || !damage->present || !res || !res->present) {
        fprintf(stderr, "presentwatch: the X server lacks DAMAGE or X-Resource\n");
        return 1;
    }
    damage_notify = damage->first_event + XCB_DAMAGE_NOTIFY;
    free(xcb_damage_query_version_reply(connection, xcb_damage_query_version(connection, 1, 1), NULL));
    free(xcb_res_query_version_reply(connection, xcb_res_query_version(connection, 1, 2), NULL));
    xcb_window_t root = xcb_setup_roots_iterator(xcb_get_setup(connection)).data->root;
    uint32_t mask = XCB_EVENT_MASK_SUBSTRUCTURE_NOTIFY;
    xcb_void_cookie_t selected = xcb_change_window_attributes_checked(connection, root, XCB_CW_EVENT_MASK, &mask);
    xcb_generic_error_t *error = xcb_request_check(connection, selected);
    if (error) {
        fprintf(stderr, "presentwatch: the root window refused its selection (error %u)\n", error->error_code);
        return 1;
    }
    printf("ready %llu\n", (unsigned long long)now_us());
    xcb_generic_event_t *event;
    while ((event = next_event(connection))) {
        xcb_damage_notify_event_t *changed = as_change(event);
        if ((event->response_type & 0x7f) == XCB_CREATE_NOTIFY) {
            xcb_create_notify_event_t *created = (xcb_create_notify_event_t *)event;
            watch(connection, created->window, created->parent);
        } else if (changed) {
            struct watched *window = find_window(changed->drawable);
            if (window) {
                // The next change reports again once this one is taken.
                xcb_damage_subtract(connection, window->damage, XCB_NONE, XCB_NONE);
                printf("change %u %llu\n", window->window, (unsigned long long)server_us(changed->timestamp));
                if (!window->shown) {
                    probe(connection, window, changed->timestamp);
                }
            }
        }
        free(event);
    }
    return 0;
}
