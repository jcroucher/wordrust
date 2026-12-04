<?php
/**
 * Checks the plugin fixture (E16c-01) before its export replaces the
 * committed one: the data shapes the T0 importers rely on are there.
 * Run with `wp eval-file`; prints TAP and exits non-zero on a failure.
 */
global $wpdb;
$n = 0;
$failed = 0;
$ok = static function ( $cond, $what ) use ( &$n, &$failed ) {
	++$n;
	if ( ! $cond ) {
		++$failed;
	}
	echo ( $cond ? 'ok' : 'not ok' ) . " $n - $what\n";
};
$count = static fn( $sql ) => (int) $wpdb->get_var( $sql );

$cpts = get_option( 'cptui_post_types' );
$ok( is_array( $cpts ) && isset( $cpts['event'], $cpts['speaker'], $cpts['guide'] ), 'CPT UI: three post types' );
$ok( isset( get_option( 'cptui_taxonomies' )['venue'] ), 'CPT UI: the venue taxonomy' );
$ok( $count( "SELECT COUNT(*) FROM {$wpdb->posts} WHERE post_type = 'acf-field-group'" ) === 3, 'ACF: three field groups as posts' );
$ok( $count( "SELECT COUNT(*) FROM {$wpdb->posts} WHERE post_type = 'acf-field'" ) >= 23, 'ACF: their fields as posts' );
$ok( $count( "SELECT COUNT(*) FROM {$wpdb->postmeta} WHERE meta_key = '_capacity' AND meta_value = 'field_capacity'" ) === 2, 'ACF: pointer rows' );
$ok( $count( "SELECT COUNT(*) FROM {$wpdb->postmeta} WHERE meta_key = 'organiser_name'" ) === 2, 'ACF: group sub-fields flattened' );
$ok( $count( "SELECT COUNT(*) FROM {$wpdb->postmeta} WHERE meta_key LIKE '\\_yoast\\_wpseo\\_%'" ) >= 10, 'Yoast: post meta' );
$ok( isset( get_option( 'wpseo_titles' )['title-post'] ), 'Yoast: title templates' );
$ok( $count( "SELECT COUNT(*) FROM {$wpdb->postmeta} WHERE meta_key LIKE 'rank\\_math\\_%'" ) >= 7, 'Rank Math: post meta' );
$ok( $count( "SELECT COUNT(*) FROM {$wpdb->prefix}redirection_items" ) === 7, 'Redirection: seven items' );
$ok( $count( "SELECT COUNT(*) FROM {$wpdb->prefix}redirection_items WHERE regex = 1" ) === 2, 'Redirection: two regexes' );
$ok( $count( "SELECT COUNT(*) FROM {$wpdb->posts} WHERE post_type = 'wpcf7_contact_form'" ) === 2, 'CF7: two forms' );
$ok( $count( "SELECT COUNT(*) FROM {$wpdb->postmeta} WHERE meta_key = '_mail_2'" ) >= 1, 'CF7: a second mail' );
$ok( $count( "SELECT COUNT(*) FROM {$wpdb->posts} WHERE post_type = 'flamingo_inbound'" ) === 3, 'Flamingo: three messages' );
$ok( $count( "SELECT COUNT(*) FROM {$wpdb->term_relationships} r JOIN {$wpdb->term_taxonomy} t USING (term_taxonomy_id) JOIN {$wpdb->terms} USING (term_id) WHERE t.taxonomy = 'flamingo_inbound_channel' AND slug = 'contact-form-1'" ) === 3, 'Flamingo: messages filed under their form' );
// Flamingo also collects the site's users as contacts.
$ok( $count( "SELECT COUNT(*) FROM {$wpdb->posts} WHERE post_type = 'flamingo_contact'" ) >= 3, 'Flamingo: the contacts' );
$ok( $count( "SELECT COUNT(*) FROM {$wpdb->posts} WHERE post_type = 'event' AND post_status = 'publish'" ) === 2, 'two events' );
echo "1..$n\n";
if ( $failed ) {
	WP_CLI::error( "$failed of $n checks failed" );
}
