<?php
/**
 * Plugin Name: Table of Contents Example
 * Description: Adds a table of contents to long posts.
 * Version: 1.2.0
 * Author: Fixture Authors
 * License: GPLv2 or later
 * License URI: https://www.gnu.org/licenses/gpl-2.0.html
 * Text Domain: gpl-toc
 */

defined( 'ABSPATH' ) || exit;

add_shortcode( 'toc', 'gpl_toc_shortcode' );
add_filter( 'the_content', 'gpl_toc_auto_insert', 20 );
add_action( 'admin_menu', 'gpl_toc_menu' );
add_action( 'admin_init', 'gpl_toc_settings' );
add_action( 'wp_enqueue_scripts', 'gpl_toc_assets' );

function gpl_toc_shortcode( $atts ) {
	$atts = shortcode_atts( array( 'depth' => 3 ), $atts, 'toc' );
	return '<nav class="toc" data-depth="' . intval( $atts['depth'] ) . '"></nav>';
}

function gpl_toc_auto_insert( $content ) {
	$opts = get_option( 'gpl_toc_options', array( 'min_headings' => 4 ) );
	if ( substr_count( $content, '<h2' ) < $opts['min_headings'] ) {
		return $content;
	}
	return gpl_toc_shortcode( array() ) . $content;
}

function gpl_toc_menu() {
	add_options_page( 'Table of Contents', 'TOC', 'manage_options', 'gpl-toc', 'gpl_toc_page' );
}

function gpl_toc_settings() {
	register_setting( 'gpl_toc', 'gpl_toc_options' );
}

function gpl_toc_assets() {
	wp_enqueue_style( 'gpl-toc', plugins_url( 'toc.css', __FILE__ ) );
}

function gpl_toc_page() {
	echo '<div class="wrap"><h1>Table of Contents</h1></div>';
}
