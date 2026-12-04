<?php
/**
 * The M8 plugin fixture site (E16c-01), run with `wp eval-file` after the T0
 * plugins are active. Every value is created through the plugin's own API or
 * stored in the shape the plugin itself stores, so the importers are tested
 * against what real sites hold. Deterministic: fixed dates, no randomness.
 */

global $wpdb;

// ---- CPT UI: two post types and a taxonomy, as its admin saves them -------
$bool = static fn( $v ) => $v ? 'true' : 'false';
$cpt = static function ( $name, $label, $singular, $public, $supports, $slug, $hierarchical = false ) use ( $bool ) {
	return array(
		'name' => $name, 'label' => $label, 'singular_label' => $singular, 'description' => "$label on the site.",
		'public' => $bool( $public ), 'publicly_queryable' => $bool( $public ), 'show_ui' => 'true',
		'show_in_nav_menus' => $bool( $public ), 'delete_with_user' => 'false', 'show_in_rest' => 'true',
		'rest_base' => '', 'rest_controller_class' => '', 'rest_namespace' => '',
		'has_archive' => $bool( $public ), 'has_archive_string' => $slug, 'exclude_from_search' => $bool( ! $public ),
		'capability_type' => 'post', 'hierarchical' => $bool( $hierarchical ), 'can_export' => 'true',
		'rewrite' => 'true', 'rewrite_slug' => $slug, 'rewrite_withfront' => 'true', 'query_var' => 'true',
		'query_var_slug' => '', 'menu_position' => '', 'show_in_menu' => 'true', 'show_in_menu_string' => '',
		'menu_icon' => 'dashicons-calendar', 'register_meta_box_cb' => null, 'supports' => $supports,
		'taxonomies' => array(), 'labels' => array( 'menu_name' => $label ), 'custom_supports' => '', 'enter_title_here' => '',
	);
};
update_option( 'cptui_post_types', array(
	'event'   => $cpt( 'event', 'Events', 'Event', true, array( 'title', 'editor', 'excerpt', 'thumbnail', 'revisions' ), 'events' ),
	'speaker' => $cpt( 'speaker', 'Speakers', 'Speaker', false, array( 'title', 'thumbnail' ), 'speakers' ),
	'guide'   => $cpt( 'guide', 'Guides', 'Guide', true, array( 'title', 'editor', 'page-attributes' ), 'guides', true ),
) );
update_option( 'cptui_taxonomies', array(
	'venue' => array(
		'name' => 'venue', 'label' => 'Venues', 'singular_label' => 'Venue', 'description' => '',
		'public' => 'true', 'publicly_queryable' => 'true', 'hierarchical' => 'true', 'show_ui' => 'true',
		'show_in_menu' => 'true', 'show_in_nav_menus' => 'true', 'query_var' => 'true', 'query_var_slug' => '',
		'rewrite' => 'true', 'rewrite_slug' => 'venue', 'rewrite_withfront' => '1', 'rewrite_hierarchical' => '0',
		'show_admin_column' => 'true', 'show_in_rest' => 'true', 'show_tagcloud' => 'false', 'sort' => 'false',
		'show_in_quick_edit' => '', 'rest_base' => '', 'rest_controller_class' => '', 'rest_namespace' => '',
		'labels' => array(), 'meta_box_cb' => '', 'default_term' => '', 'object_types' => array( 'event' ),
	),
) );
// CPT UI registers them on `init`; this request started before the options existed.
register_post_type( 'event', array( 'public' => true, 'label' => 'Events', 'has_archive' => 'events', 'rewrite' => array( 'slug' => 'events' ), 'supports' => array( 'title', 'editor', 'excerpt', 'thumbnail' ) ) );
register_post_type( 'speaker', array( 'public' => false, 'show_ui' => true, 'label' => 'Speakers', 'supports' => array( 'title' ) ) );
register_post_type( 'guide', array( 'public' => true, 'hierarchical' => true, 'label' => 'Guides', 'rewrite' => array( 'slug' => 'guides' ) ) );
register_taxonomy( 'venue', array( 'event' ), array( 'hierarchical' => true, 'label' => 'Venues', 'rewrite' => array( 'slug' => 'venue' ) ) );

$harbour = wp_insert_term( 'Harbour Hall', 'venue', array( 'slug' => 'harbour-hall' ) );
$annex   = wp_insert_term( 'The Annex', 'venue', array( 'slug' => 'annex', 'parent' => $harbour['term_id'] ) );

$date = static fn( $d ) => array( 'post_date' => $d, 'post_date_gmt' => $d );
$speaker = wp_insert_post( array( 'post_type' => 'speaker', 'post_title' => 'Ada Lovelace', 'post_status' => 'publish' ) + $date( '2026-01-05 10:00:00' ) );
$parent_guide = wp_insert_post( array( 'post_type' => 'guide', 'post_title' => 'Getting started', 'post_status' => 'publish', 'post_content' => '<p>Start here.</p>' ) + $date( '2026-01-06 10:00:00' ) );
wp_insert_post( array( 'post_type' => 'guide', 'post_title' => 'Installing', 'post_status' => 'publish', 'post_parent' => $parent_guide, 'menu_order' => 2, 'post_content' => '<p>Install it.</p>' ) + $date( '2026-01-07 10:00:00' ) );

// ---- ACF: field groups through its own import, values through update_field --
acf_import_field_group( array(
	'key' => 'group_event_details', 'title' => 'Event details',
	'location' => array( array( array( 'param' => 'post_type', 'operator' => '==', 'value' => 'event' ) ) ),
	'fields' => array(
		array( 'key' => 'field_subtitle', 'name' => 'subtitle', 'label' => 'Subtitle', 'type' => 'text', 'maxlength' => 120 ),
		array( 'key' => 'field_capacity', 'name' => 'capacity', 'label' => 'Capacity', 'type' => 'number', 'min' => 1, 'max' => 5000, 'required' => 1 ),
		array( 'key' => 'field_price', 'name' => 'price', 'label' => 'Price', 'type' => 'number', 'step' => 0.01 ),
		array( 'key' => 'field_status', 'name' => 'event_status', 'label' => 'Status', 'type' => 'select', 'choices' => array( 'draft' => 'Draft', 'confirmed' => 'Confirmed', 'cancelled' => 'Cancelled' ) ),
		array( 'key' => 'field_audience', 'name' => 'audience', 'label' => 'Audience', 'type' => 'checkbox', 'choices' => array( 'kids' => 'Kids', 'adults' => 'Adults', 'seniors' => 'Seniors' ) ),
		array( 'key' => 'field_featured', 'name' => 'featured', 'label' => 'Featured', 'type' => 'true_false' ),
		array( 'key' => 'field_start_date', 'name' => 'start_date', 'label' => 'Date', 'type' => 'date_picker' ),
		array( 'key' => 'field_starts_at', 'name' => 'starts_at', 'label' => 'Starts at', 'type' => 'date_time_picker' ),
		array( 'key' => 'field_doors', 'name' => 'doors', 'label' => 'Doors open', 'type' => 'time_picker' ),
		array( 'key' => 'field_website', 'name' => 'website', 'label' => 'Website', 'type' => 'url' ),
		array( 'key' => 'field_contact', 'name' => 'contact_email', 'label' => 'Contact', 'type' => 'email' ),
		array( 'key' => 'field_notes', 'name' => 'notes', 'label' => 'Notes', 'type' => 'textarea' ),
		array( 'key' => 'field_details', 'name' => 'details', 'label' => 'Details', 'type' => 'wysiwyg' ),
		array( 'key' => 'field_tickets', 'name' => 'tickets', 'label' => 'Tickets', 'type' => 'link' ),
		array( 'key' => 'field_colour', 'name' => 'colour', 'label' => 'Colour', 'type' => 'color_picker' ),
		array( 'key' => 'field_speakers', 'name' => 'speakers', 'label' => 'Speakers', 'type' => 'relationship', 'post_type' => array( 'speaker' ) ),
		array( 'key' => 'field_map', 'name' => 'map', 'label' => 'Map', 'type' => 'google_map' ),
		array( 'key' => 'field_secret', 'name' => 'door_code', 'label' => 'Door code', 'type' => 'password' ),
		array( 'key' => 'field_meta_group', 'name' => 'organiser', 'label' => 'Organiser', 'type' => 'group', 'sub_fields' => array(
			array( 'key' => 'field_org_name', 'name' => 'name', 'label' => 'Name', 'type' => 'text' ),
			array( 'key' => 'field_org_phone', 'name' => 'phone', 'label' => 'Phone', 'type' => 'text' ),
		) ),
	),
) );
acf_import_field_group( array(
	'key' => 'group_article_extras', 'title' => 'Article extras',
	'location' => array( array( array( 'param' => 'post_type', 'operator' => '==', 'value' => 'post' ) ) ),
	'fields' => array(
		array( 'key' => 'field_kicker', 'name' => 'kicker', 'label' => 'Kicker', 'type' => 'text' ),
		array( 'key' => 'field_reading', 'name' => 'reading_minutes', 'label' => 'Reading time', 'type' => 'number' ),
	),
) );
// A rule set the importer can't express: reported.
acf_import_field_group( array(
	'key' => 'group_landing', 'title' => 'Landing extras',
	'location' => array( array(
		array( 'param' => 'post_type', 'operator' => '==', 'value' => 'page' ),
		array( 'param' => 'page_template', 'operator' => '==', 'value' => 'template-landing.php' ),
	) ),
	'fields' => array( array( 'key' => 'field_cta', 'name' => 'cta_text', 'label' => 'Call to action', 'type' => 'text' ) ),
) );

$events = array();
foreach ( array( array( 'Harbour lights', '2026-07-01', 120, 'confirmed' ), array( 'Night market', '2026-08-15', 400, 'draft' ) ) as $i => $e ) {
	$id = wp_insert_post( array( 'post_type' => 'event', 'post_title' => $e[0], 'post_status' => 'publish', 'post_content' => '<p>' . $e[0] . ' at the harbour.</p>', 'post_excerpt' => 'An evening event.' ) + $date( '2026-02-0' . ( $i + 1 ) . ' 09:00:00' ) );
	wp_set_object_terms( $id, array( $i ? $annex['term_id'] : $harbour['term_id'] ), 'venue' );
	update_field( 'subtitle', 'Edition ' . ( $i + 1 ), $id );
	update_field( 'capacity', $e[2], $id );
	update_field( 'price', '12.50', $id );
	update_field( 'event_status', $e[3], $id );
	update_field( 'audience', array( 'kids', 'adults' ), $id );
	update_field( 'featured', $i === 0 ? 1 : 0, $id );
	update_field( 'start_date', str_replace( '-', '', $e[1] ), $id );
	update_field( 'starts_at', $e[1] . ' 19:30:00', $id );
	update_field( 'doors', '19:00:00', $id );
	update_field( 'website', 'https://example.org/events/' . ( $i + 1 ), $id );
	update_field( 'contact_email', 'events@example.org', $id );
	update_field( 'notes', "Bring a coat.\nLimited seating.", $id );
	update_field( 'details', "<p>Programme <strong>details</strong>.</p>\n\n<p>Second paragraph.</p>", $id );
	update_field( 'tickets', array( 'title' => 'Book now', 'url' => 'https://example.org/book', 'target' => '_blank' ), $id );
	update_field( 'colour', '#1d4ed8', $id );
	update_field( 'speakers', array( $speaker ), $id );
	update_field( 'map', array( 'address' => 'Harbour Rd', 'lat' => '-23.38', 'lng' => '150.51', 'zoom' => 14 ), $id );
	update_field( 'door_code', '4321', $id );
	update_field( 'organiser', array( 'name' => 'Harbour Trust', 'phone' => '07 4000 0000' ), $id );
	$events[] = $id;
}

// ---- Posts with Yoast and Rank Math meta ------------------------------------
$cat = wp_insert_term( 'News', 'category', array( 'slug' => 'news' ) );
$posts = array();
foreach ( array( 'Yoast one', 'Yoast two', 'Yoast three', 'Rank Math one', 'Rank Math two' ) as $i => $title ) {
	$id = wp_insert_post( array( 'post_title' => $title, 'post_status' => 'publish', 'post_content' => "<p>$title body.</p>", 'post_category' => array( $cat['term_id'] ) ) + $date( '2026-03-0' . ( $i + 1 ) . ' 08:00:00' ) );
	update_field( 'kicker', 'Kicker ' . ( $i + 1 ), $id );
	update_field( 'reading_minutes', 3 + $i, $id );
	$posts[] = $id;
}
$yoast = array(
	array( '_yoast_wpseo_title' => '%%title%% %%sep%% %%sitename%%', '_yoast_wpseo_metadesc' => 'The first Yoast post.', '_yoast_wpseo_focuskw' => 'harbour', '_yoast_wpseo_opengraph-title' => 'Share title', '_yoast_wpseo_primary_category' => $cat['term_id'] ),
	array( '_yoast_wpseo_metadesc' => 'Only a description.', '_yoast_wpseo_meta-robots-noindex' => '1', '_yoast_wpseo_canonical' => 'https://fixture.example.test/yoast-one/' ),
	array( '_yoast_wpseo_title' => 'Custom %%category%% title %%page%%', '_yoast_wpseo_meta-robots-nofollow' => '1', '_yoast_wpseo_bctitle' => 'Crumb' ),
);
foreach ( $yoast as $i => $meta ) {
	foreach ( $meta as $k => $v ) {
		update_post_meta( $posts[ $i ], $k, $v );
	}
}
$titles = get_option( 'wpseo_titles', array() );
$titles = array_merge( is_array( $titles ) ? $titles : array(), array(
	'separator' => 'sc-dash', 'title-post' => '%%title%% %%page%% %%sep%% %%sitename%%', 'metadesc-post' => '%%excerpt%%',
	'title-page' => '%%title%% %%sep%% %%sitename%%', 'noindex-attachment' => true, 'title-event' => '%%title%% (event) %%sep%% %%sitename%%',
) );
update_option( 'wpseo_titles', $titles );
$rank = array(
	array( 'rank_math_title' => '%title% %sep% %sitename%', 'rank_math_description' => 'Rank Math description.', 'rank_math_focus_keyword' => 'market', 'rank_math_robots' => array( 'index', 'follow' ) ),
	array( 'rank_math_description' => 'Second Rank Math post.', 'rank_math_robots' => array( 'noindex' ), 'rank_math_canonical_url' => 'https://fixture.example.test/rank-math-one/', 'rank_math_facebook_title' => 'FB title' ),
);
foreach ( $rank as $i => $meta ) {
	foreach ( $meta as $k => $v ) {
		update_post_meta( $posts[ 3 + $i ], $k, $v );
	}
}
update_option( 'rank-math-options-titles', array( 'title_separator' => '|', 'pt_post_title' => '%title% %sep% %sitename%', 'pt_post_description' => '%excerpt%' ) );

// ---- Redirection: its own create, in its own tables -------------------------
$group = $wpdb->get_var( "SELECT id FROM {$wpdb->prefix}redirection_groups ORDER BY id LIMIT 1" );
$redirects = array(
	array( 'url' => '/old-about', 'action_data' => array( 'url' => '/about/' ), 'action_code' => 301 ),
	array( 'url' => '/promo', 'action_data' => array( 'url' => '/events/harbour-lights/' ), 'action_code' => 302 ),
	array( 'url' => '^/blog/(.*)$', 'regex' => true, 'action_data' => array( 'url' => '/news/$1' ), 'action_code' => 301 ),
	array( 'url' => '^/(\d+)/(\d+)/?$', 'regex' => true, 'action_data' => array( 'url' => '/archive/$1-$2' ), 'action_code' => 301 ),
	array( 'url' => '/gone-page', 'action_type' => 'error', 'action_code' => 410 ),
	array( 'url' => '/members', 'match_type' => 'login', 'action_data' => array( 'logged_in' => '/account/', 'logged_out' => '/login/' ), 'action_code' => 302 ),
	array( 'url' => '/old-disabled', 'action_data' => array( 'url' => '/' ), 'action_code' => 301, 'status' => 'disabled' ),
);
foreach ( $redirects as $r ) {
	$item = Red_Item::create( array_merge( array( 'group_id' => (int) $group, 'match_type' => 'url', 'action_type' => 'url', 'regex' => false ), $r ) );
	if ( is_wp_error( $item ) ) {
		WP_CLI::error( 'Redirection: ' . $item->get_error_message() . ' for ' . $r['url'] );
	}
}

// ---- Contact Form 7 and Flamingo ----------------------------------------------
$booking = wpcf7_save_contact_form( array(
	'title' => 'Event booking',
	'form' => "<label> Your name\n    [text* your-name autocomplete:name] </label>\n\n<label> Your email\n    [email* your-email] </label>\n\n<label> Seats\n    [number seats min:1 max:10 \"2\"] </label>\n\n<label> Session\n    [select session \"Morning\" \"Evening\"] </label>\n\n[checkbox extras use_label_element \"Parking\" \"Dinner\"]\n\n[radio how-heard default:1 \"Friend\" \"Online\"]\n\n<label> Message\n    [textarea your-message] </label>\n\n[acceptance terms] I agree to the terms. [/acceptance]\n\n[file ticket-proof limit:1mb filetypes:pdf|jpg]\n\n[quiz harbour \"Which city?|Rockhampton\"]\n\n[recaptcha]\n\n[submit \"Book\"]",
	'mail' => array(
		'active' => true, 'subject' => '[_site_title] booking: [your-name]', 'sender' => '[_site_title] <wordpress@fixture.example.test>',
		'recipient' => 'bookings@example.org', 'body' => "From: [your-name] <[your-email]>\nSeats: [seats]\nSession: [session]\n\n[your-message]\n\n-- \nSent from [_site_url] at [_date] [_time]",
		'additional_headers' => 'Reply-To: [your-email]', 'attachments' => '[ticket-proof]', 'use_html' => false, 'exclude_blank' => false,
	),
	'mail_2' => array(
		'active' => true, 'subject' => 'Your booking', 'sender' => '[_site_title] <wordpress@fixture.example.test>', 'recipient' => '[your-email]',
		'body' => "Thanks [your-name], we have your booking.", 'additional_headers' => '', 'attachments' => '', 'use_html' => true, 'exclude_blank' => false,
	),
	'additional_settings' => "skip_mail: off\non_sent_ok: \"location = 'https://example.org/thanks';\"",
) );
$default = get_posts( array( 'post_type' => 'wpcf7_contact_form', 'title' => 'Contact form 1', 'numberposts' => 1 ) );
$contact = wp_insert_post( array( 'post_type' => 'page', 'post_title' => 'Contact', 'post_name' => 'contact', 'post_status' => 'publish',
	'post_content' => '[contact-form-7 id="' . ( $default ? $default[0]->ID : 0 ) . '" title="Contact form 1"]' ) + $date( '2026-01-02 10:00:00' ) );
wp_insert_post( array( 'post_type' => 'page', 'post_title' => 'Book', 'post_name' => 'book', 'post_status' => 'publish',
	'post_content' => "<p>Book a seat.</p>\n[contact-form-7 id=\"" . $booking->id() . '" title="Event booking"]' ) + $date( '2026-01-03 10:00:00' ) );

// CF7 files each message under a channel term (Contact Form 7 › the form's
// slug) when it saves one; adding messages directly needs the terms first.
$cf7_channel = wp_insert_term( 'Contact Form 7', Flamingo_Inbound_Message::channel_taxonomy, array( 'slug' => 'contact-form-7' ) );
wp_insert_term( 'Contact form 1', Flamingo_Inbound_Message::channel_taxonomy, array( 'slug' => 'contact-form-1', 'parent' => $cf7_channel['term_id'] ) );
foreach ( array( array( 'Ann', 'ann@example.org', 'Hello there' ), array( 'Ben', 'ben@example.org', 'A question' ), array( 'Cat', 'cat@example.org', 'Feedback' ) ) as $i => $m ) {
	Flamingo_Contact::add( array( 'email' => $m[1], 'name' => $m[0] ) );
	Flamingo_Inbound_Message::add( array(
		'channel' => 'contact-form-1', 'subject' => $m[2], 'from' => "$m[0] <$m[1]>", 'from_name' => $m[0], 'from_email' => $m[1],
		'fields' => array( 'your-name' => $m[0], 'your-email' => $m[1], 'your-subject' => $m[2], 'your-message' => "Message $i." ),
		'meta' => array( 'remote_ip' => '192.0.2.' . ( 10 + $i ), 'url' => 'https://fixture.example.test/contact/', 'date' => '2026-04-0' . ( $i + 1 ), 'time' => '10:00' ),
		'timestamp' => strtotime( '2026-04-0' . ( $i + 1 ) . ' 10:00:00 UTC' ),
	) );
}

WP_CLI::success( 'plugin fixture data created' );
