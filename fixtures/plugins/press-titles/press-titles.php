<?php
/**
 * Plugin Name: Press Titles
 * Description: Marks every page title as from the press office. The oracle's reference plugin (E16c-11): its behaviour maps to seo.meta.transform@1.
 * Version: 1.0.0
 * License: GPLv2 or later
 */

add_filter(
	'document_title_parts',
	function ( $parts ) {
		if ( isset( $parts['title'] ) && ! is_front_page() ) {
			$parts['title'] .= ' (Press)';
		}
		return $parts;
	}
);
